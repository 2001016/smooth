use super::*;
use std::fs;
use std::sync::mpsc::RecvTimeoutError;
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL};

struct Temp(PathBuf);
impl Temp {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("smooth-names-{}-{test}-{}", std::process::id(), crate::util::now()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn finish(catalog: &mut Catalog, readers: &Readers) {
    for _ in 0..100 {
        if !catalog.work(true) {
            return;
        }
        catalog.advance(true, readers);
    }
    panic!("catalog did not settle");
}

#[test]
fn project_uses_only_its_own_subtree() {
    // Set up two independent, preloaded roots so this test doesn't touch a real drive.
    let mut catalog = Catalog::new(vec![r"D:\项目".into(), r"D:\项目旧".into()], vec![]);
    for (id, name) in [(0, "资料"), (1, "旧表.xlsx"), (2, "成本明细.xlsx")] {
        let mut page = Page::default();
        page.push(name, id == 0, 0);
        catalog.install(Task { id, path: catalog.path(id), refresh: false }, page, false);
    }
    let query = Query::project("", r"D:\项目", Kind::Excel);
    let hits = catalog.results(&query);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, r"D:\项目\资料\成本明细.xlsx");
    assert!(catalog.results(&Query::project(r"D:\项目旧\", r"D:\项目", Kind::All)).is_empty());
    assert!(catalog.results(&Query::project("", r"D:\不存在", Kind::All)).is_empty());
    assert_eq!(catalog.results(&Query::new("*.xlsx")).len(), 2);
}

#[test]
fn project_only_catalog_never_falls_back_to_fixed_drives() {
    for dir in [r"D:\", r"\\server\share", r"D:\.hidden", r"D:\AppData\Example", r"Z:\NoSuchDrive"] {
        let catalog = Catalog::project(dir.into(), vec![r"D:\".into()]);
        assert!(catalog.roots.is_empty());
        assert!(!catalog.work(true));
    }
}

#[test]
fn local_only_no_body_no_hidden_no_depth_limit() {
    let tmp = Temp::new("ordinary");
    let root = &tmp.0;
    let base = root.join("目录".repeat(2));
    let deep = (0..17).fold(base.clone(), |dir, i| dir.join(i.to_string()));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("原始台账.txt"), "body-only-canary").unwrap();
    let hidden = root.join("不可见.txt");
    fs::write(&hidden, "").unwrap();
    unsafe { SetFileAttributesW(&HSTRING::from(hidden.as_os_str()), FILE_ATTRIBUTE_HIDDEN) }.unwrap();
    for name in [".private", "AppData"] {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("不可见.txt"), "").unwrap();
    }
    let mut catalog = Catalog::new(vec![root.clone()], vec![base.join(".."), root.join(".private"), PathBuf::from(r"\\server\share")]);
    let readers = Readers::new(&catalog.roots);
    finish(&mut catalog, &readers);
    for q in ["台账", "YSTZ", "原始台账.TXT", "*.txt"] {
        let found = catalog.results(&Query::new(q));
        assert_eq!(found.len(), 1, "{q}");
        assert_eq!(Path::new(&found[0].path), deep.join("原始台账.txt"));
    }
    for q in ["不可见", "body-only-canary", r"\\server\share\台账", r"D:\elsewhere\台账", "AppData"] {
        assert!(catalog.results(&Query::new(q)).is_empty(), "{q}");
    }
    let q = Query::new(&format!("{}\\台账", base.display()));
    assert_eq!(catalog.results(&q).len(), 1);
    let alternate = Query::new(&format!("{}\\台账", base.to_string_lossy().to_uppercase()));
    assert_eq!(catalog.results(&alternate).len(), 1);
    assert!(allowed(&deep, &catalog.roots, None));
    for denied in [root.join(r"..\other"), root.join(".private"), PathBuf::from(r"\\host\share"), PathBuf::from("C:temp")] {
        assert!(!allowed(&denied, &catalog.roots, None));
    }
}

#[test]
fn rename_and_overflow_repair_keep_other_pages_and_drop_old_children() {
    let tmp = Temp::new("rename");
    let root = &tmp.0;
    for name in ["A", "B"] {
        let dir = root.join(name).join("Notes");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("相同文件名.md"), "").unwrap();
    }
    let mut catalog = Catalog::new(vec![root.clone()], vec![]);
    let readers = Readers::new(&catalog.roots);
    finish(&mut catalog, &readers);
    let query = Query::new("相同文件名");
    assert_eq!(catalog.results(&query).len(), 2);
    fs::rename(root.join("A"), root.join("Z")).unwrap();
    catalog.changed(root, Some(HashSet::from([root.clone()])));
    finish(&mut catalog, &readers);
    let names = catalog.results(&query);
    assert_eq!(names.len(), 2);
    assert!(names.iter().any(|h| Path::new(&h.path).starts_with(root.join("Z"))));
    assert!(names.iter().all(|h| !Path::new(&h.path).starts_with(root.join("A"))));
    fs::remove_file(root.join(r"Z\Notes\相同文件名.md")).unwrap();
    catalog.changed(root, None);
    assert_eq!(catalog.results(&query).len(), 2);
    finish(&mut catalog, &readers);
    let names = catalog.results(&query);
    assert_eq!(names.len(), 1);
    assert!(Path::new(&names[0].path).starts_with(root.join("B")));
}

#[test]
fn live_updates_also_cover_idle_and_a_repeated_query() {
    let tmp = Temp::new("updates");
    let root = &tmp.0;
    let (out, inbox) = channel::<Batch>();
    let (tx, rx) = channel();
    let event = Arc::new(Event::new(false).unwrap());
    let search = Search { tx, wake: event.clone() };
    let catalog = Catalog::new(vec![root.clone()], vec![]);
    let worker = std::thread::spawn(move || {
        run(
            rx,
            &event,
            catalog,
            Arc::new(move |b| {
                let _ = out.send(b);
            }),
        )
    });
    let expect = |token: &Arc<str>, names: &[&str]| {
        let until = Instant::now() + Duration::from_secs(6);
        loop {
            match inbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(batch) if Arc::ptr_eq(token, &batch.query) && !batch.pending && batch.hits.len() == names.len() && names.iter().all(|n| batch.hits.iter().any(|h| h.name == *n)) => return,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => panic!("missing live update for {names:?}"),
                Err(RecvTimeoutError::Disconnected) => panic!("worker exited"),
            }
        }
    };
    let token: Arc<str> = "随记".into();
    search.set(Some(token.clone()));
    expect(&token, &[]);
    let file = root.join("随记.txt");
    fs::write(&file, "").unwrap();
    expect(&token, &["随记.txt"]);
    let target = HSTRING::from(file.as_os_str());
    unsafe { SetFileAttributesW(&target, FILE_ATTRIBUTE_HIDDEN) }.unwrap();
    expect(&token, &[]);
    unsafe { SetFileAttributesW(&target, FILE_ATTRIBUTE_NORMAL) }.unwrap();
    expect(&token, &["随记.txt"]);
    let next = root.join("年度随记.txt");
    fs::rename(&file, &next).unwrap();
    expect(&token, &["年度随记.txt"]);
    search.set(None);
    fs::remove_file(next).unwrap();
    let again: Arc<str> = "随记".into();
    assert!(!Arc::ptr_eq(&token, &again));
    search.set(Some(again.clone()));
    expect(&again, &[]);
    drop(search);
    worker.join().unwrap();
}

#[test]
fn project_worker_filters_real_subfolders_and_drops_stale_types() {
    let tmp = Temp::new("project-worker");
    let dir = tmp.0.join("项目 A");
    let other = tmp.0.join("项目 AB");
    fs::create_dir_all(dir.join("报表")).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("成本.xlsx"), "").unwrap();
    fs::write(dir.join("报表").join("成本.XLSM"), "").unwrap();
    fs::write(dir.join("成本.PDF"), "").unwrap();
    fs::write(dir.join("成本.docx"), "").unwrap();
    let root = dir.to_str().unwrap();
    // On Windows the default temp folder is often under excluded AppData.
    if !query::project_path(&dir) || !crate::stats::fixed().iter().any(|d| root.starts_with(&format!("{d}:\\"))) {
        return;
    }
    let (out, inbox) = channel::<Batch>();
    let index = Search::project(
        root.to_owned(),
        Arc::new(move |batch| {
            let _ = out.send(batch);
        }),
    )
    .unwrap();
    let expect = |text: &str, kind: Kind, title: &str| {
        let key: Arc<str> = text.into();
        assert!(index.set_project(key.clone(), root, kind));
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let batch = inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
            if Arc::ptr_eq(&batch.query, &key) && !batch.pending {
                assert_eq!(batch.hits.len(), 1);
                assert_eq!(batch.hits[0].name, title);
                assert!(Path::new(&batch.hits[0].path).starts_with(&dir));
                break;
            }
        }
    };
    expect("", Kind::Excel, "成本.XLSM");
    assert!(index.set_project("成本".into(), root, Kind::Word));
    expect("成本", Kind::Pdf, "成本.PDF");
    expect("成本", Kind::Word, "成本.docx");
    expect("", Kind::Folder, "报表");
    drop(index);
}
