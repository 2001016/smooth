//! A local catalog of ordinary file and folder names with optional encrypted checkpoints.
//! One worker owns the pages, observes name changes and ranks queries. No
//! directory traversal or file reads run on the input thread.
mod cache;
mod journal;
mod protect;

/// Reuse account-bound storage for local diagnostics. There is no plaintext fallback.
pub fn save_diagnostics(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let data = protect::seal(bytes).ok_or_else(|| std::io::Error::other("account protection unavailable"))?;
    smooth_core::store::write_atomic(path, &data)
}
pub fn load_diagnostics(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).ok()?;
    const MAX: u64 = 2 * 1024 * 1024;
    let size = file.metadata().ok()?.len();
    if size > MAX {
        return None;
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != size {
        return None;
    }
    protect::open(&bytes)
}
mod query;
mod read;
mod snapshot;
#[cfg(test)]
mod tests;
mod watch;
use super::Hit;
use crate::Post;
pub use cache::forget as forget_cache;
use query::{Best, Page, Scope};
pub use query::{Kind, Query};
use read::{Readers, Task};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use watch::{Event, Watch};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, INFINITE, THREAD_PRIORITY_BELOW_NORMAL};

pub struct Batch {
    // Allocation identity also distinguishes retyping the exact same text.
    pub query: Arc<str>,
    pub hits: Vec<Hit>,
    pub pending: bool,
}

enum Order {
    Query(Option<Arc<str>>, Option<String>, Kind),
    Stop,
}

pub struct Search {
    tx: Sender<Order>,
    wake: Arc<Event>,
    stopped: Arc<AtomicBool>,
}

impl Search {
    /// Start on app launch for cached searches, otherwise only on the first query.
    pub fn start(projects: Vec<String>, remember: bool, post: Post<Batch>) -> Option<Self> {
        Self::spawn(None, projects, remember, post)
    }

    /// An independent catalog for use when all-drive search is off.
    /// It only enumerates and watches the selected directory, never its siblings.
    pub fn project(root: String, post: Post<Batch>) -> Option<Self> {
        Self::spawn(Some(PathBuf::from(root)), vec![], false, post)
    }

    fn spawn(project: Option<PathBuf>, projects: Vec<String>, remember: bool, post: Post<Batch>) -> Option<Self> {
        let (tx, rx) = channel();
        let wake = Arc::new(Event::new(false).ok()?);
        let event = wake.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let checkpoint = remember.then(|| stopped.clone());
        std::thread::Builder::new()
            .name("local names".into())
            .spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                let roots: Vec<_> = crate::stats::fixed().into_iter().map(|d| PathBuf::from(format!("{d}:\\"))).collect();
                if let Some(root) = project {
                    run(rx, &event, Catalog::project(root, roots), post, None);
                    return;
                }
                let mut priority = vec![];
                if let Some(home) = super::home().map(PathBuf::from) {
                    priority.extend(["Desktop", "Documents", "Downloads", "Pictures"].map(|name| home.join(name)));
                    priority.push(home);
                }
                priority.extend(projects.into_iter().map(PathBuf::from));
                run(rx, &event, Catalog::new(roots, priority), post, checkpoint);
            })
            .ok()?;
        Some(Self { tx, wake, stopped })
    }

    pub fn set(&self, text: Option<Arc<str>>) -> bool {
        self.send(Order::Query(text, None, Kind::All))
    }

    pub fn set_filtered(&self, text: Arc<str>, kind: Kind) -> bool {
        self.send(Order::Query(Some(text), None, kind))
    }

    pub fn set_project(&self, text: Arc<str>, root: &str, kind: Kind) -> bool {
        self.send(Order::Query(Some(text), Some(root.into()), kind))
    }

    fn send(&self, order: Order) -> bool {
        let sent = self.tx.send(order).is_ok();
        self.wake.signal();
        sent
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.tx.send(Order::Stop);
        self.wake.signal();
    }
}

// Hidden, system, reparse point, offline, recall on open, recall on data access.
const SKIP: u32 = 0x2 | 0x4 | 0x400 | 0x1000 | 0x40000 | 0x400000;

fn ordinary_dir(path: &Path, windows: Option<&Path>) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    !name.starts_with('.') && !name.eq_ignore_ascii_case("AppData") && windows.is_none_or(|p| !p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
}

// Recheck ancestors when revisiting a directory after a filesystem change.
// A previously ordinary parent could have been replaced with a junction.
fn allowed(path: &Path, roots: &[PathBuf], windows: Option<&Path>) -> bool {
    let mut parts = path.components();
    let Some(Component::Prefix(p)) = parts.next() else { return false };
    if !matches!(p.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
        return false;
    }
    let Some(root) = roots.iter().find(|r| path.starts_with(r)) else { return false };
    let Ok(tail) = path.strip_prefix(root) else { return false };
    let mut dir = root.clone();
    for c in tail.components() {
        let Component::Normal(name) = c else { return false };
        dir.push(name);
        if !ordinary_dir(&dir, windows) || !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & SKIP == 0) {
            return false;
        }
    }
    true
}

const UNUSED: usize = usize::MAX;

/// The parent and row number locate the folder name on the parent's page.
/// Only matching rows and the next small batch of reads need full paths.
struct Node {
    parent: usize,
    slot: usize,
    page: Page,
    loaded: bool,
    priority: bool,
}

impl Node {
    fn new(parent: usize, slot: usize, priority: bool) -> Self {
        Self { parent, slot, page: Page::default(), loaded: false, priority }
    }
}

struct Catalog {
    roots: Vec<PathBuf>,
    // In project-only mode roots is the one selected folder, but directory
    // validation still starts at the drive to catch replaced ancestors.
    drives: Option<Vec<PathBuf>>,
    priority: Vec<PathBuf>,
    nodes: Vec<Node>,
    free: Vec<usize>,
    todo: VecDeque<usize>,
    later: VecDeque<usize>,
    dirty: HashSet<usize>,
    repair: VecDeque<usize>,
    invalid: HashSet<usize>,
    modified: HashSet<usize>,
}

impl Catalog {
    fn new(roots: Vec<PathBuf>, priority: Vec<PathBuf>) -> Self {
        let nodes = (0..roots.len()).map(|i| Node::new(i, 0, true)).collect();
        let todo = (0..roots.len()).collect();
        Self { roots, drives: None, priority, nodes, todo, later: VecDeque::new(), dirty: HashSet::new(), invalid: HashSet::new(), modified: HashSet::new(), repair: VecDeque::new(), free: vec![] }
    }

    fn project(root: PathBuf, drives: Vec<PathBuf>) -> Self {
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
        let valid = query::project_path(&root) && allowed(&root, &drives, windows.as_deref());
        let mut catalog = Self::new(if valid { vec![root] } else { vec![] }, vec![]);
        catalog.drives = Some(drives);
        catalog
    }

    fn drive(&self, mut id: usize) -> usize {
        while id >= self.roots.len() {
            id = self.nodes[id].parent;
        }
        id
    }

    fn mark_changes(&mut self, drive: usize, dirs: &HashSet<u64>) {
        if dirs.is_empty() {
            return;
        }
        for (id, node) in self.nodes.iter().enumerate() {
            if node.loaded && dirs.contains(&node.page.directory_id) && self.drive(id) == drive {
                self.dirty.insert(id);
            }
        }
    }

    fn path(&self, mut id: usize) -> PathBuf {
        let mut names = Vec::new();
        while id >= self.roots.len() {
            let node = &self.nodes[id];
            id = node.parent;
            names.push(self.nodes[id].page.name(node.slot));
        }
        let mut path = self.roots[id].clone();
        path.extend(names.into_iter().rev());
        path
    }

    /// Resolve only directories already discovered by enumeration. User input
    /// and change notifications are never treated as paths to open directly.
    fn locate(&self, path: &Path) -> Option<usize> {
        let (mut id, rest) = self.roots.iter().enumerate().find_map(|(i, root)| {
            let mut parts = path.components();
            for parent in root.components() {
                if !parts.next()?.as_os_str().eq_ignore_ascii_case(parent.as_os_str()) {
                    return None;
                }
            }
            Some((i, parts))
        })?;
        for part in rest {
            let Component::Normal(name) = part else { return None };
            let name = name.to_str()?;
            if name.starts_with('.') || name.eq_ignore_ascii_case("AppData") {
                return None;
            }
            let page = &self.nodes[id].page;
            let found = page.folders().find(|(n, _)| n.eq_ignore_ascii_case(name));
            id = found
                .or_else(|| {
                    if name.is_ascii() {
                        return None;
                    }
                    let lower = name.to_lowercase();
                    page.folders().find(|(n, _)| n.to_lowercase() == lower)
                })?
                .1;
        }
        Some(id)
    }

    fn discard(&mut self, id: usize) {
        let mut gone = vec![id];
        while let Some(i) = gone.pop() {
            let node = &mut self.nodes[i];
            gone.extend(node.page.folders().map(|(_, child)| child));
            *node = Node::new(UNUSED, 0, false);
            self.dirty.remove(&i);
            self.free.push(i);
        }
    }

    fn install(&mut self, task: Task, mut page: Page, repair: bool) -> bool {
        let id = task.id;
        // An earlier result in the same repair batch may have removed a subtree.
        if self.nodes[id].parent == UNUSED || (task.refresh && self.path(id) != task.path) {
            return false;
        }
        let old = std::mem::take(&mut self.nodes[id].page);
        let mut keep = HashMap::new();
        if old.directory_id != 0 && old.directory_id != page.directory_id {
            // A different directory can be recreated under exactly the same name.
            for (_, child) in old.folders() {
                self.discard(child);
            }
        } else {
            keep.extend(old.folders());
        }
        let priority = self.nodes[id].priority;
        page.link(|slot, name| {
            if let Some(child) = keep.remove(name) {
                self.nodes[child].slot = slot;
                if task.refresh && !repair && old.directory_id != 0 && self.nodes[child].loaded && self.nodes[child].page.directory_id == 0 {
                    self.dirty.insert(child);
                }
                if repair && self.nodes[child].loaded {
                    self.repair.push_back(child);
                }
                return child;
            }
            // Priority paths are hints only. They never add a root or bypass the
            // normal directory attribute checks.
            let first = priority && self.priority.iter().any(|p| p.starts_with(task.path.join(name)));
            let node = Node::new(id, slot, first);
            let child = if let Some(i) = self.free.pop() {
                self.nodes[i] = node;
                i
            } else {
                self.nodes.push(node);
                self.nodes.len() - 1
            };
            if first {
                self.todo.push_front(child);
            } else if matches!(name, "Program Files" | "Program Files (x86)" | "node_modules" | "vendor" | "target" | "__pycache__") {
                self.later.push_back(child);
            } else {
                self.todo.push_back(child);
            }
            child
        });
        for removed in keep.into_values() {
            self.discard(removed);
        }
        let changed = old != page;
        if changed {
            self.modified.insert(self.drive(id));
        }
        self.nodes[id].page = page;
        self.nodes[id].loaded = true;
        changed
    }

    fn changed(&mut self, root: &Path, dirs: Option<HashSet<PathBuf>>) {
        if let Some(dirs) = dirs {
            for dir in dirs {
                if let Some(id) = self.locate(&dir) {
                    if self.nodes[id].loaded {
                        self.dirty.insert(id);
                    }
                }
            }
        } else if let Some(id) = self.locate(root) {
            self.invalid.insert(id);
        }
    }

    fn building(&self) -> bool {
        !self.todo.is_empty() || !self.later.is_empty()
    }

    fn work(&self, active: bool) -> bool {
        self.building() || active && !(self.dirty.is_empty() && self.repair.is_empty() && self.invalid.is_empty())
    }

    /// New queries and individual changes take precedence over a full pass.
    /// After an overflow, reconcile pages in place so existing matches stay live.
    fn advance(&mut self, active: bool, readers: &Readers) -> bool {
        if active && !self.dirty.is_empty() {
            let tasks: Vec<_> = self.dirty.iter().take(readers.count * 24).map(|&id| Task { id, path: self.path(id), refresh: true }).collect();
            let mut changed = false;
            for (task, page) in readers.read(tasks) {
                self.dirty.remove(&task.id);
                changed |= self.install(task, page, false);
            }
            return changed;
        }
        let repair = !self.building();
        if repair && self.repair.is_empty() {
            self.repair.extend(self.invalid.drain());
        }
        let mut batch = Vec::with_capacity(readers.count * 24);
        while batch.len() < readers.count * 24 {
            let entry = if repair { self.repair.pop_front() } else { self.todo.pop_front().or_else(|| self.later.pop_front()) };
            let Some(id) = entry else { break };
            let node = &self.nodes[id];
            if node.parent != UNUSED && node.loaded == repair {
                batch.push(Task { id, path: self.path(id), refresh: repair || self.drives.is_some() });
            }
        }
        let mut changed = false;
        for (task, page) in readers.read(batch) {
            changed |= self.install(task, page, repair);
        }
        changed
    }

    fn results(&self, query: &Query) -> Vec<Hit> {
        let mut best = Best::default();
        if matches!(query.scope, Scope::Invalid) {
            return vec![];
        }
        if let Scope::Project(prefix) | Scope::Under(prefix) = &query.scope {
            let Some(root) = self.locate(prefix) else { return vec![] };
            if matches!(query.scope, Scope::Project(_)) {
                let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
                if !allowed(&self.path(root), self.drives.as_deref().unwrap_or(&self.roots), windows.as_deref()) {
                    return vec![];
                }
            }
            let mut dirs = vec![root];
            while let Some(id) = dirs.pop() {
                let page = &self.nodes[id].page;
                best.add(query, id, page);
                dirs.extend(page.folders().map(|(_, child)| child));
            }
        } else {
            for (id, node) in self.nodes.iter().enumerate() {
                best.add(query, id, &node.page);
            }
        }
        best.finish(|i| self.path(i))
    }
}

fn run(rx: Receiver<Order>, event: &Event, mut catalog: Catalog, post: Post<Batch>, checkpoint: Option<Arc<AtomicBool>>) {
    let readers = Readers::new(catalog.drives.as_deref().unwrap_or(&catalog.roots), checkpoint.is_some());
    if readers.count == 0 {
        return;
    }
    let mut watches: Vec<_> = catalog.roots.iter().filter_map(|p| Watch::open(p).ok()).collect();
    let mut unwatched: Vec<_> = catalog.roots.iter().filter(|p| !watches.iter().any(|w| w.root == **p)).cloned().collect();
    // Watch before sampling the journal so changes during loading cannot fall in a gap.
    let mut cache = checkpoint.and_then(|stopped| cache::Cache::restore(&mut catalog, stopped));
    let mut priming = cache.is_some();
    let mut idle_at = None;
    let mut active = None;
    let mut next = Instant::now();
    let mut retry = Instant::now() + Duration::from_secs(15);
    let mut previous = None;
    let mut was_pending = false;
    let mut publish = false;
    loop {
        while let Ok(order) = rx.try_recv() {
            match order {
                Order::Stop => return,
                Order::Query(text, project, kind) => {
                    active = text.map(|s| {
                        let query = if let Some(root) = project {
                            Query::project(&s, &root, kind)
                        } else {
                            let mut query = Query::new(&s);
                            query.kind = kind;
                            query
                        };
                        (query, s)
                    });
                    previous = None;
                    publish = active.is_some();
                    next = Instant::now();
                    if publish && next >= retry {
                        for path in &unwatched {
                            catalog.changed(path, None);
                        }
                        retry = next + Duration::from_secs(15);
                    }
                }
            }
        }
        let searching = active.is_some();
        // Batch bursts of changes while Start is closed. No polling when idle.
        let maintain = searching || priming || idle_at.is_some_and(|at| Instant::now() >= at);
        let building = catalog.work(searching);
        let changed = catalog.work(maintain) && catalog.advance(maintain, &readers);
        let pending = catalog.work(searching);
        publish |= searching && (changed || building != pending);
        if let Some((q, text)) = &active {
            if publish && (Instant::now() >= next || building && !pending) {
                let mut hits = catalog.results(q);
                // On a gap in the journal, only show cached paths which still
                // exist and remain within our local, visible search boundary.
                if pending && (!catalog.dirty.is_empty() || !catalog.invalid.is_empty() || !catalog.repair.is_empty()) {
                    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
                    hits.retain(|hit| {
                        let path = Path::new(&hit.path);
                        path.parent().is_some_and(|dir| allowed(dir, catalog.drives.as_deref().unwrap_or(&catalog.roots), windows.as_deref()))
                            && std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & SKIP == 0 && m.is_dir() == hit.folder)
                    });
                }
                if previous.as_ref() != Some(&hits) || was_pending != pending {
                    was_pending = pending;
                    post(Batch { query: text.clone(), hits: hits.clone(), pending });
                    previous = Some(hits);
                }
                next = Instant::now() + Duration::from_millis(if pending { 280 } else { 65 });
                publish = false;
            }
        }
        let mut save_at = None;
        if let Some(cache) = &mut cache {
            cache.checkpoint(&mut catalog);
            if !catalog.work(true) {
                priming = false;
                idle_at = None;
                save_at = cache.deadline(&catalog);
            } else if !maintain {
                idle_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(800));
            }
        }
        let timeout = if catalog.work(maintain) {
            0
        } else if let Some(at) = [publish.then_some(next), idle_at, save_at].into_iter().flatten().min() {
            at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1
        } else {
            INFINITE
        };
        if let Some(i) = watch::wait(event, &watches, timeout) {
            let root = watches[i].root.clone();
            match watches[i].take() {
                Ok(dirs) => catalog.changed(&root, dirs),
                Err(_) => {
                    watches.swap_remove(i);
                    catalog.changed(&root, None);
                    unwatched.push(root);
                }
            }
        }
    }
}
