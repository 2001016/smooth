//! Local, account-protected checkpoints. One stale or disconnected drive
//! cannot invalidate the others. All enumeration, loading and sealing run off
//! the window thread. A missed write only makes the next journal replay longer.
use super::journal::{Cursor, Identity, Volume};
use super::snapshot::{Snapshot, LIMIT};
use super::{protect, Catalog};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const FOLDER: &str = ".file-index";
const INTERVAL: Duration = Duration::from_secs(30 * 60);
const OFFLINE_OR_LINK: u32 = 0x400 | 0x1000 | 0x40000 | 0x400000;
static WRITE: Mutex<()> = Mutex::new(());

fn local_dir(base: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let root = roots.iter().find(|root| base.starts_with(root))?;
    let mut path = root.clone();
    for component in base.strip_prefix(root).ok()?.components() {
        let Component::Normal(name) = component else { return None };
        path.push(name);
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && m.file_attributes() & OFFLINE_OR_LINK == 0) {
            return None;
        }
    }
    Some(path.join(FOLDER))
}

fn ordinary(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & OFFLINE_OR_LINK == 0)
}

fn file(dir: &Path, root: &Path) -> Option<PathBuf> {
    let Component::Prefix(prefix) = root.components().next()? else { return None };
    let Prefix::Disk(letter) = prefix.kind() else { return None };
    Some(dir.join(format!("{}.bin", char::from(letter))))
}

fn read(path: &Path, identity: Identity) -> Option<Snapshot> {
    let f = OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).ok()?;
    let meta = f.metadata().ok()?;
    let limit = LIMIT + 65536;
    if !meta.is_file() || meta.file_attributes() & OFFLINE_OR_LINK != 0 || meta.len() > limit as u64 {
        return None;
    }
    let mut ciphertext = Vec::with_capacity(meta.len() as usize);
    f.take(limit as u64 + 1).read_to_end(&mut ciphertext).ok()?;
    if ciphertext.len() != meta.len() as usize {
        return None;
    }
    let bytes = protect::open(&ciphertext)?;
    drop(ciphertext);
    Snapshot::read(&bytes, identity)
}

fn write(path: &Path, bytes: &[u8], stopped: &AtomicBool) -> std::io::Result<()> {
    let _guard = WRITE.lock().unwrap_or_else(|err| err.into_inner());
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let Some(dir) = path.parent() else { return Ok(()) };
    if !ordinary(dir) {
        fs::create_dir(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut stream = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let result = stream.write_all(bytes).and_then(|_| stream.sync_all());
    drop(stream);
    let result = result.and_then(|_| {
        if stopped.load(Ordering::Acquire) {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        fs::rename(&tmp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn purge(dir: &Path) {
    let _guard = WRITE.lock().unwrap_or_else(|err| err.into_inner());
    if !ordinary(dir) {
        return;
    }
    // This directory is private to this feature. Never recursively remove it.
    for letter in 'A'..='Z' {
        for extension in ["bin", "tmp"] {
            let _ = fs::remove_file(dir.join(format!("{letter}.{extension}")));
        }
    }
    let _ = fs::remove_dir(dir);
}

pub fn forget() {
    let roots: Vec<_> = crate::stats::fixed().into_iter().map(|d| PathBuf::from(format!("{d}:\\"))).collect();
    if let Some(dir) = local_dir(&crate::util::data_dir(), &roots) {
        purge(&dir);
    }
}

struct Drive {
    path: PathBuf,
    identity: Identity,
    mark: Cursor,
    due: Instant,
    save: bool,
}

pub(super) struct Cache {
    drives: Vec<Option<Drive>>,
    stopped: Arc<AtomicBool>,
}

impl Cache {
    pub fn restore(catalog: &mut Catalog, stopped: Arc<AtomicBool>) -> Option<Self> {
        let dir = local_dir(&crate::util::data_dir(), &catalog.roots)?;
        Some(Self::load(catalog, dir, stopped))
    }

    pub fn load(catalog: &mut Catalog, dir: PathBuf, stopped: Arc<AtomicBool>) -> Self {
        let mut drives = vec![];
        for id in 0..catalog.roots.len() {
            let root = &catalog.roots[id];
            let Some((volume, path)) = Volume::open(root).zip(file(&dir, root)) else {
                drives.push(None);
                continue;
            };
            let mut save = true;
            let mut age = Duration::ZERO;
            if ordinary(&dir) {
                if let Some(snapshot) = read(&path, volume.identity) {
                    age = fs::symlink_metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
                    let changes = volume.changes(snapshot.cursor);
                    save = changes.is_none() && volume.cursor.journal != 0;
                    snapshot.install(catalog, id, changes);
                }
            }
            drives.push(Some(Drive { path, identity: volume.identity, mark: volume.cursor, due: Instant::now() + INTERVAL.saturating_sub(age), save }));
        }
        Self { drives, stopped }
    }

    // Only drives whose visible directory entries changed get a delayed
    // write. No periodic disk walk, per-keystroke save, or idle timer.
    pub fn deadline(&self, catalog: &Catalog) -> Option<Instant> {
        catalog.modified.iter().filter_map(|&root| self.drives[root].as_ref().map(|d| d.due)).min()
    }

    // Advance a resume point only with the drive watched and before draining
    // the corresponding changes. Playing a change twice is safe, missing one
    // by sampling the journal after serializing the directory tree is not.
    pub fn checkpoint(&mut self, catalog: &mut Catalog) {
        if catalog.work(true) || self.stopped.load(Ordering::Acquire) {
            return;
        }
        for (id, drive) in self.drives.iter_mut().enumerate() {
            let Some(drive) = drive else { continue };
            if !drive.save && Instant::now() >= drive.due && catalog.modified.contains(&id) {
                drive.due = Instant::now() + INTERVAL;
                let Some(now) = Volume::open(&catalog.roots[id]).filter(|v| v.identity == drive.identity) else { continue };
                if let Some(changes) = now.changes(drive.mark) {
                    catalog.mark_changes(id, &changes);
                } else if now.cursor.journal != 0 {
                    catalog.invalid.insert(id);
                }
                drive.mark = now.cursor;
                drive.save = true;
                if catalog.work(true) {
                    return;
                }
            }
            if !drive.save {
                continue;
            }
            drive.save = false;
            drive.due = Instant::now() + INTERVAL;
            catalog.modified.remove(&id);
            let Some(data) = Snapshot::write(catalog, id, drive.identity, drive.mark) else { continue };
            let stopped = self.stopped.clone();
            let path = drive.path.clone();
            let _ = std::thread::Builder::new().name("save file index".into()).spawn(move || {
                if let Some(ciphertext) = protect::seal(&data) {
                    drop(data);
                    let _ = write(&path, &ciphertext, &stopped);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{finish, Temp};
    use super::super::{Query, Readers};
    use super::*;

    #[test]
    fn per_drive_storage_is_atomic_and_cannot_be_recreated_after_opt_out() {
        let tmp = Temp::new("disk-cache");
        let root = tmp.0.join("drive");
        let dir = tmp.0.join(FOLDER);
        fs::create_dir(&root).unwrap();
        let volume = Volume::open(&root).unwrap();
        let path = file(&dir, &root).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        fs::write(root.join("本地搜索测试.TXT"), "only the body").unwrap();
        let new = || Catalog::new(vec![root.clone()], vec![]);
        let readers = Readers::new(std::slice::from_ref(&root), true);
        let mut index = new();
        let mut store = Cache::load(&mut index, dir.clone(), stopped.clone());
        store.checkpoint(&mut index);
        assert!(!path.exists());
        finish(&mut index, &readers);
        store.checkpoint(&mut index);
        let until = Instant::now() + Duration::from_secs(4);
        while !path.is_file() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(12).any(|b| b == "本地搜索".as_bytes()));
        assert!(!path.with_extension("tmp").exists());
        assert!(read(&path, volume.identity).is_some());

        let mut reopened = new();
        let mut cache = Cache::load(&mut reopened, dir.clone(), stopped.clone());
        assert!(!reopened.building());
        assert_eq!(reopened.results(&Query::new("本地搜索")).len(), 1);
        finish(&mut reopened, &readers);
        fs::remove_file(root.join("本地搜索测试.TXT")).unwrap();
        reopened.changed(&root, Some(std::collections::HashSet::from([root.clone()])));
        finish(&mut reopened, &readers);
        assert!(reopened.results(&Query::new("本地搜索")).is_empty());
        assert!(cache.deadline(&reopened).is_some());
        cache.drives[0].as_mut().unwrap().due = Instant::now();
        cache.checkpoint(&mut reopened);
        finish(&mut reopened, &readers);
        cache.checkpoint(&mut reopened);
        assert!(cache.deadline(&reopened).is_none());
        let until = Instant::now() + Duration::from_secs(4);
        while fs::read(&path).unwrap() == bytes && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let updated = read(&path, volume.identity).unwrap();
        let mut without_old_result = new();
        updated.install(&mut without_old_result, 0, Some(Default::default()));
        assert!(without_old_result.results(&Query::new("本地搜索")).is_empty());

        let mut corrupt = bytes.clone();
        corrupt.truncate(18);
        write(&path, &corrupt, &stopped).unwrap();
        let mut broken = new();
        Cache::load(&mut broken, dir.clone(), stopped.clone());
        assert!(broken.building());
        assert!(broken.results(&Query::new("本地搜索")).is_empty());
        stopped.store(true, Ordering::Release);
        fs::write(dir.join("unrelated.txt"), "keep").unwrap();
        purge(&dir);
        write(&path, &bytes, &stopped).unwrap();
        cache.checkpoint(&mut reopened);
        assert!(!path.exists());
        assert_eq!(fs::read(dir.join("unrelated.txt")).unwrap(), b"keep");
    }

    #[test]
    fn cache_location_must_be_on_a_known_local_volume() {
        let tmp = Temp::new("cache-path");
        let roots = vec![tmp.0.clone()];
        assert_eq!(local_dir(&tmp.0, &roots).unwrap(), tmp.0.join(FOLDER));
        for bad in [PathBuf::from(r"\\host\share"), PathBuf::from(r"C:relative"), tmp.0.join(r"..\elsewhere")] {
            assert!(local_dir(&bad, &roots).is_none());
        }
    }
}
