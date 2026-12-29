//! Short parallel batches keep filesystem latency off the input and query threads.
use super::query::Page;
use super::{allowed, ordinary_dir, SKIP};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

fn list(dir: &Path, roots: &[PathBuf], windows: Option<&Path>, refresh: bool, identify: bool) -> Page {
    let mut page = Page::default();
    if !roots.iter().any(|r| r == dir) {
        let safe = if refresh { allowed(dir, roots, windows) } else { std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & SKIP == 0) };
        if !safe {
            return page;
        }
    }
    if identify {
        page.directory_id = super::journal::directory_id(dir).unwrap_or(0);
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return page };
    for e in entries.flatten() {
        // On Windows DirEntry already has these attributes, including the date.
        let Ok(m) = e.metadata() else { continue };
        if m.file_attributes() & SKIP != 0 || !(m.is_dir() || m.is_file()) {
            continue;
        }
        let Ok(name) = e.file_name().into_string() else { continue };
        if m.is_dir() && !ordinary_dir(&e.path(), windows) {
            continue;
        }
        page.push(&name, m.is_dir(), m.last_write_time());
    }
    page.finish();
    page
}

pub(super) struct Task {
    pub id: usize,
    pub path: PathBuf,
    pub refresh: bool,
}

type Pages = Vec<(Task, Page)>;

pub(super) struct Readers {
    work: Sender<Vec<Task>>,
    done: Receiver<Pages>,
    pub count: usize,
}

impl Readers {
    pub fn new(roots: &[PathBuf], identify: bool) -> Self {
        let (work, rx) = channel::<Vec<Task>>();
        let (tx, done) = channel();
        let rx = Arc::new(Mutex::new(rx));
        let mut count = 0;
        let n = std::thread::available_parallelism().map_or(1, |n| (n.get() / 3).clamp(1, 4));
        for _ in 0..n {
            let (rx, tx, roots) = (rx.clone(), tx.clone(), roots.to_vec());
            let reader = std::thread::Builder::new().name("name pages".into()).spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
                loop {
                    let Ok(batch) = rx.lock().unwrap().recv() else { return };
                    let results = batch
                        .into_iter()
                        .map(|task| {
                            let page = list(&task.path, &roots, windows.as_deref(), task.refresh, identify);
                            (task, page)
                        })
                        .collect();
                    if tx.send(results).is_err() {
                        break;
                    }
                }
            });
            count += usize::from(reader.is_ok());
        }
        Self { work, done, count }
    }

    pub fn read(&self, jobs: Vec<Task>) -> Pages {
        let mut batches = 0;
        let mut jobs = jobs.into_iter();
        let size = jobs.len().div_ceil(self.count).max(1);
        while jobs.len() > 0 {
            let part = jobs.by_ref().take(size).collect();
            if self.work.send(part).is_ok() {
                batches += 1;
            }
        }
        let mut out = vec![];
        for result in self.done.iter().take(batches) {
            out.extend(result);
        }
        out
    }
}
