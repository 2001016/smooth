use super::*;
use std::fs;
use std::sync::mpsc::RecvTimeoutError;
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL};

pub(super) struct Temp(pub(super) PathBuf);
impl Temp {
    pub(super) fn new(test: &str) -> Self {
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

pub(super) fn finish(catalog: &mut Catalog, readers: &Readers) {
    for _ in 0..100 {
        if !catalog.work(true) {
            return;
        }
        catalog.advance(true, readers);
    }
    panic!("catalog did not settle");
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
    let readers = Readers::new(&catalog.roots, false);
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
    let readers = Readers::new(&catalog.roots, false);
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
    let search = Search { tx, wake: event.clone(), stopped: Arc::new(AtomicBool::new(false)) };
    let catalog = Catalog::new(vec![root.clone()], vec![]);
    let worker = std::thread::spawn(move || {
        run(
            rx,
            &event,
            catalog,
            Arc::new(move |b| {
                let _ = out.send(b);
            }),
            None,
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
fn encrypted_snapshot_reopens_without_enumeration_and_rejects_wrong_volume_or_layout() {
    use super::journal::{Cursor, Volume};
    use super::snapshot::Snapshot;
    let tmp = Temp::new("snapshot");
    let root = tmp.0.join("root");
    for name in ["甲", "乙"] {
        let dir = root.join(name).join("notes");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("试验纪要.TXT"), "sample-body-unique").unwrap();
    }
    let volume = Volume::open(&root).unwrap();
    let mut before = Catalog::new(vec![root.clone()], vec![]);
    let readers = Readers::new(&before.roots, true);
    assert!(Snapshot::write(&before, 0, volume.identity, Cursor::default()).is_none());
    finish(&mut before, &readers);
    let data = Snapshot::write(&before, 0, volume.identity, volume.cursor).unwrap();
    assert!(!data.windows(18).any(|b| b == b"sample-body-unique"));
    let sealed = protect::seal(&data).unwrap();
    let mut resumed = Catalog::new(vec![root], vec![]);
    let restored = Snapshot::read(&protect::open(&sealed).unwrap(), volume.identity).unwrap();
    assert!(restored.cursor == volume.cursor);
    restored.install(&mut resumed, 0, Some(HashSet::new()));
    assert!(!resumed.work(true));
    for q in ["试验纪要", "试验纪要.txt", "SYJY", "*.txt", "notes", "甲"] {
        let search = Query::new(q);
        let paths = |c: &Catalog| c.results(&search).into_iter().map(|h| h.path).collect::<HashSet<_>>();
        assert!(!paths(&before).is_empty(), "{q}");
        assert_eq!(paths(&before), paths(&resumed), "{q}");
    }
    let mut wrong = volume.identity;
    wrong.serial ^= 1;
    assert!(Snapshot::read(&data, wrong).is_none());
    for n in [0, 13, 29, data.len() - 1] {
        assert!(Snapshot::read(&data[..n], volume.identity).is_none());
    }
    let mut extra = data.clone();
    extra.push(0);
    assert!(Snapshot::read(&extra, volume.identity).is_none());
    let mut elevated = data;
    elevated[12] ^= 1;
    assert!(Snapshot::read(&elevated, volume.identity).is_none());
}

#[test]
fn offline_changes_appear_using_only_affected_directories_and_recover_after_gap() {
    use super::journal::{directory_id, Volume};
    use super::snapshot::Snapshot;
    let tmp = Temp::new("offline");
    let root = &tmp.0;
    let notes = root.join("笔记");
    let keep = root.join("留存");
    fs::create_dir(&notes).unwrap();
    fs::create_dir(&keep).unwrap();
    fs::write(keep.join("相同内容.txt"), "ok").unwrap();
    for name in ["原始.txt", "隐藏.txt", "删除.txt"] {
        fs::write(notes.join(name), "note").unwrap();
    }
    let mut original = Catalog::new(vec![root.clone()], vec![]);
    let readers = Readers::new(&original.roots, true);
    let volume = Volume::open(root).unwrap();
    finish(&mut original, &readers);
    let data = Snapshot::write(&original, 0, volume.identity, volume.cursor).unwrap();
    fs::rename(notes.join("原始.txt"), notes.join("改名.txt")).unwrap();
    fs::remove_file(notes.join("删除.txt")).unwrap();
    unsafe { SetFileAttributesW(&HSTRING::from(notes.join("隐藏.txt").as_os_str()), FILE_ATTRIBUTE_HIDDEN) }.unwrap();
    fs::create_dir(notes.join("新增")).unwrap();
    fs::write(notes.join(r"新增\新文件.txt"), "").unwrap();

    let id = directory_id(&notes).unwrap();
    let current = Volume::open(root).unwrap();
    if let Some(observed) = current.changes(volume.cursor) {
        assert!(observed.contains(&id));
    }
    let mut stale = volume.cursor;
    stale.journal ^= 1;
    assert!(current.changes(stale).is_none());
    let mut future = volume.cursor;
    future.next = current.cursor.next + 1;
    assert!(current.changes(future).is_none());
    for changes in [Some(HashSet::from([id])), None] {
        let gap = changes.is_none();
        let mut restored = Catalog::new(vec![root.clone()], vec![]);
        Snapshot::read(&data, current.identity).unwrap().install(&mut restored, 0, changes);
        assert!(!restored.building());
        assert_eq!(restored.results(&Query::new("相同内容")).len(), 1);
        if gap {
            assert_eq!(restored.invalid.len(), 1);
        } else {
            assert_eq!(restored.dirty, HashSet::from([restored.locate(&notes).unwrap()]));
        }
        finish(&mut restored, &readers);
        for name in ["改名", "新文件", "相同内容"] {
            assert_eq!(restored.results(&Query::new(name)).len(), 1);
        }
        for name in ["删除", "隐藏", "原始"] {
            assert!(restored.results(&Query::new(name)).is_empty());
        }
    }
}

#[test]
fn replacing_a_directory_with_the_same_name_removes_stale_descendants() {
    let tmp = Temp::new("replace");
    let root = &tmp.0;
    let notes = root.join("资料");
    fs::create_dir_all(notes.join("记录")).unwrap();
    fs::write(notes.join(r"记录\旧名字.txt"), "").unwrap();
    let mut catalog = Catalog::new(vec![root.clone()], vec![]);
    let readers = Readers::new(&catalog.roots, true);
    finish(&mut catalog, &readers);
    let id = journal::directory_id(&notes).unwrap();
    fs::rename(&notes, root.join(".old")).unwrap();
    fs::create_dir_all(notes.join("记录")).unwrap();
    fs::write(notes.join(r"记录\新名字.txt"), "").unwrap();
    catalog.mark_changes(0, &HashSet::from([id]));
    finish(&mut catalog, &readers);
    let found = catalog.results(&Query::new("名字"));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "新名字.txt");
}

#[test]
fn cache_rows_cannot_escape_a_search_root() {
    for illegal in [".", "..", "a/child", r"\other", "C:extra", "bad\0name", "AppData", ".folder"] {
        let mut page = Page::default();
        page.push(illegal, true, 0);
        let mut data = vec![];
        page.encode(&mut data);
        assert!(Page::decode(&mut data.as_slice()).is_none(), "{illegal}");
    }
    let mut malicious = [0; 12];
    malicious[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Page::decode(&mut malicious.as_slice()).is_none());
}
