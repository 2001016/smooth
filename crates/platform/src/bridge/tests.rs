use super::*;
use std::fs;
use std::path::PathBuf;

/// Keep fixtures on the local test worktree. The ordinary project filter
/// deliberately excludes Windows's default AppData temporary directory.
struct Fixture(PathBuf);

impl Fixture {
    fn new(tag: &str) -> Self {
        let name = format!("smooth-bridge-{}-{}-{tag}", std::process::id(), crate::util::now());
        let folder = std::env::current_dir().unwrap().join(name);
        fs::create_dir(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for file in fs::read_dir(&self.0).unwrap().flatten() {
            let _ = fs::remove_file(file.path());
        }
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn tools_are_local_and_require_matching_pins() {
    assert_eq!(fingerprint(Tool::Arke, ""), Err(Error::Unconfigured));
    assert!(matches!(verified(Tool::Arke, "arke.exe", ""), Err(Error::Unconfigured)));
    for bad in
        [r"\\share\drive\arke.exe", r"\\?\D:\arke.exe", r"C:arke.exe", r"C:\..\arke.exe", r"C:\AUX.txt\arke.exe", r"D:\project\file:ads", r"D:\.\arke.exe", r"D:\a.\arke.exe", r"D:/a/arke.exe", r"C:\"]
    {
        assert!(!local(bad), "{bad}");
    }
    let dir = Fixture::new("pin");
    let path = dir.0.join("Arke.exe");
    let exe = path.to_str().unwrap();
    fs::write(&path, b"not executable").unwrap();
    assert_eq!(fingerprint(Tool::Arke, exe), Err(Error::InvalidPath));
    let mut image = [0; 100];
    image[..2].copy_from_slice(b"MZ");
    image[60] = 80;
    image[80..84].copy_from_slice(b"PE\0\0");
    fs::write(&path, image).unwrap();
    assert_eq!(fingerprint(Tool::Argus, exe), Err(Error::InvalidPath));
    let pin = fingerprint(Tool::Arke, exe).unwrap();
    assert_eq!(pin, crate::util::sha256(&image));
    {
        let (cmd, _guard) = verified(Tool::Arke, exe, &pin).unwrap();
        assert_eq!(cmd.get_program(), path.as_os_str());
        assert_eq!(cmd.get_args().len(), 0);
        assert!(fs::write(&path, b"x").is_err());
    }
    image[99] = 3;
    fs::write(&path, image).unwrap();
    assert!(matches!(verified(Tool::Arke, exe, &pin), Err(Error::Changed)));
}

#[test]
fn request_uses_only_plain_words_typed_filters_and_a_specific_root() {
    let root = r"D:\项目 2026\资料";
    for text in ["", "  ", "tag:备忘", "dm:today", "content:secret", "folder:", "*.xlsx", ">> \"run\"", r"..\sibling", "a\nb", "A/B", "a?b", "\0"] {
        assert_eq!(search_request(root, text, Kind::All), Err(Error::UnsupportedQuery), "{text}");
    }
    for bad in ["", "D:\\", r"\\server\folder", r"C:\Users\root\AppData", r"D:\A\..\other"] {
        assert_eq!(search_request(bad, "成本", Kind::All), Err(Error::InvalidPath), "{bad}");
    }
    let req = search_request(root, " 成本  2026-08 ", Kind::Excel).unwrap();
    assert_eq!(req, json!({"v":1,"cmd":"search","scope":"folder","path":root,"query":"成本 2026-08 ext:xls;xlsx;xlsm;xlsb;xlt;xltx;xltm;csv","limit":LIMIT,"kind":"file"}));
    assert_eq!(search_request(root, "成本", Kind::Folder).unwrap()["kind"], "folder");
    assert_eq!(search_request(root, "成本", Kind::All).unwrap().get("kind"), None);
}

#[test]
fn malformed_unavailable_and_oversized_replies_are_not_results() {
    for (s, success) in [(r#"{"v":1,"ok":true}"#, false), (r#"{"v":2,"ok":true}"#, true), ("[]", true), ("garbage", true), (r#"{"v":1,"error":null}"#, true)] {
        assert_eq!(parse_reply(s.as_bytes(), success), Err(Error::Failed));
    }
    assert_eq!(parse_reply(br#"{"v":1,"error":{"code":"unavailable"}}"#, false), Err(Error::Unavailable));
    assert_eq!(parse_reply(&vec![b' '; MAX_REPLY + 1], true), Err(Error::Failed));
    assert_eq!(parse_reply(br#"{"v":1,"ok":true}"#, true).unwrap()["ok"], true);
    for s in [
        json!({"hits":[],"more":"true","total":1}),
        json!({"hits":[],"more":false}),
        json!({"hits":[],"more":false,"total":1}),
        json!({"hits":[{"path":1,"is_dir":true}],"total":null,"more":true}),
        json!({"hits":vec![Value::Null;LIMIT+1],"total":null,"more":true}),
    ] {
        assert_eq!(validate_hits(&s, r"C:\项目", "成本", Kind::All), Err(Error::Failed));
    }
}

#[test]
fn accepts_only_existing_matches_inside_the_selected_tree() {
    let d = Fixture::new("scope");
    let root = d.0.to_str().unwrap();
    let file = d.0.join("成本 表.XLSM");
    let other = d.0.join("成本.pdf");
    let foreign = d.0.join("说明.xlsm");
    fs::write(&file, []).unwrap();
    fs::write(&other, []).unwrap();
    fs::write(&foreign, []).unwrap();
    let inputs =
        [file.clone(), other, foreign, file.clone(), d.0.join("成本已删除.xlsx"), PathBuf::from(format!(r"{root}2\成本.xlsx")), d.0.join(r"..\成本.xlsx"), PathBuf::from(r"\\server\share\成本.xlsx")];
    let hits: Vec<_> = inputs.iter().map(|path| json!({"path":path,"is_dir":false})).collect();
    let reply = json!({"hits":hits,"more":true,"total":null});
    let found = validate_hits(&reply, root, "成本", Kind::Excel).unwrap();
    assert!(found.more);
    assert_eq!(found.hits, vec![Hit { name: "成本 表.XLSM".into(), path: file.to_string_lossy().into(), folder: false }]);
}

#[test]
fn background_work_stops_before_launch_for_invalid_or_cancelled_searches() {
    let stop = std::sync::atomic::AtomicBool::new(true);
    let root = Fixture::new("supplement");
    let roots = vec![root.0.to_str().unwrap().to_string()];
    let search = |q: &str| search_folders("", "", &roots, q, Kind::All, false, &stop);
    assert_eq!(search("预算"), Err(Error::Unavailable));
    stop.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(search("预算"), Err(Error::Unconfigured));
    assert_eq!(search("content:secret"), Err(Error::UnsupportedQuery));
    assert_eq!(search_folders("", "", &[r"\\other\root".into()], "预算", Kind::All, false, &stop), Err(Error::InvalidPath));
}

#[test]
fn folder_browse_reveal_and_stale_file_are_distinct() {
    let p = r"D:\项目 A\技术 & 成本";
    let browse = open_request(p, OpenMode::Folder, true).unwrap();
    assert_eq!(browse, json!({"v":1,"cmd":"open","path":p,"new_tab":true}));
    let reveal = open_request(p, OpenMode::Reveal, true).unwrap();
    assert_eq!(reveal, json!({"v":1,"cmd":"open","path":r"D:\项目 A","select":["技术 & 成本"],"new_tab":true}));
    assert_eq!(open_request(p, OpenMode::Folder, false), Err(Error::InvalidPath));
    assert_eq!(open_request(p, OpenMode::Reveal, false).unwrap()["path"], p);
}

#[test]
fn fixed_monitor_destinations() {
    use ArgusPage::*;
    let pages = [Processes, Performance, Services, Startup, Network];
    assert_eq!(pages.map(ArgusPage::slug), ["processes", "performance", "services", "startup", "network"]);
    assert_eq!(pages.map(ArgusPage::shortcut), ["Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5"]);
}

#[test]
fn explicit_folder_open_checks_the_pin_even_without_system_association() {
    let dir = Fixture::new("open");
    let path = dir.0.to_str().unwrap();
    assert_eq!(open_folder("", "", path), Err(Error::Unconfigured));
    assert_eq!(open_folder("", "", &format!(r"{path}\missing")), Err(Error::InvalidPath));
}
