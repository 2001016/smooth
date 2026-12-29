//! What typing in Start finds.
use crate::state::*;
use crate::ui::g;
use smooth_core::i18n::tr;
use smooth_core::removal::Remove;
use smooth_core::{calc, quickadd, search};

/// Pages of Windows settings people look for, with words they might type.
const PAGES: &[(&str, &str, char)] = &[
    ("Display", "ms-settings:display", g::SCREEN),
    ("Sound", "ms-settings:sound", g::SPEAKER),
    ("Bluetooth and devices", "ms-settings:bluetooth", g::BLUETOOTH),
    ("Wi-Fi", "ms-settings:network-wifi", g::WIFI[4]),
    ("Network and internet", "ms-settings:network", g::NETWORK),
    ("Wallpaper", "ms-settings:personalization-background", g::PICTURE),
    ("Colours", "ms-settings:personalization-colors", g::BRUSH),
    ("Installed apps", "ms-settings:appsfeatures", g::APPS),
    ("Default apps", "ms-settings:defaultapps", g::APPS),
    ("Startup apps", "ms-settings:startupapps", g::APPS),
    ("Windows Update", "ms-settings:windowsupdate", g::RESTART),
    ("Power and sleep", "ms-settings:powersleep", g::POWER),
    ("Storage", "ms-settings:storagesense", g::DISK),
    ("Mouse", "ms-settings:mousetouchpad", g::SETTINGS),
    ("Keyboard", "ms-settings:easeofaccess-keyboard", g::KEYBOARD),
    ("Language and region", "ms-settings:regionlanguage", g::GLOBE),
    ("Date and time", "ms-settings:dateandtime", g::CLOCK),
    ("Printers and scanners", "ms-settings:printers", g::FILE),
    ("Accounts", "ms-settings:yourinfo", g::PERSON),
    ("Privacy and security", "ms-settings:privacy", g::SHIELD),
    ("Windows Security", "windowsdefender:", g::SHIELD),
    ("Night light", "ms-settings:nightlight", g::NIGHT),
    ("Taskbar", "ms-settings:taskbar", g::APPS),
    ("About this PC", "ms-settings:about", g::INFO),
];

fn hit(title: &str, sub: &str, icon: IconRef, kind: &'static str, act: Act, score: i32) -> Hit {
    Hit { title: title.into(), sub: sub.into(), icon, act, kind, more: vec![], score }
}

pub fn app_hit(st: &State, id: &str, score: i32) -> Hit {
    let key = st.cfg.bar.icons.get(id).cloned().unwrap_or(id.into());
    let game = id.starts_with("steam:");
    let mut h = hit(&st.app_name(id), "", IconRef::App(key), if game { tr("Game") } else { tr("App") }, Act::Launch(id.into()), score);
    h.more = with_app(st, id).concat();
    h
}
/// Where the program of an app is.
pub fn place(st: &State, id: &str) -> Option<(char, &'static str, Act)> {
    let a = st.app(id);
    let act = match a {
        // A pinned program goes by its path.
        None if id.contains(":\\") => Act::Reveal(id.into()),
        Some(a) if a.target.contains(":\\") => Act::Reveal(a.target.clone()),
        Some(a) if !a.place.is_empty() => Act::Url(a.place.clone()),
        _ => return None,
    };
    Some((g::FOLDER, tr("Open file location"), act))
}
/// What else can be done with an app: to run it, to have it at hand, to be rid of it.
pub fn with_app(st: &State, id: &str) -> [Vec<(char, &'static str, Act)>; 3] {
    let mut run = vec![];
    if !id.starts_with("steam:") {
        run.push((g::SHIELD, tr("Run as administrator"), Act::Admin(id.into())));
    }
    run.extend(place(st, id));
    if let Some((family, _)) = id.split_once('!') {
        run.push((g::SETTINGS, tr("App settings"), Act::Url(format!("ms-settings:appsfeatures-app?{family}"))));
    }
    let mut v = vec![];
    let start = crate::views::start::pinned(st).iter().any(|p| p == id);
    v.push(if start { (g::UNPIN, tr("Unpin from Start"), Act::StartPin(id.into(), false)) } else { (g::PIN, tr("Pin to Start"), Act::StartPin(id.into(), true)) });
    let bar = st.pins().iter().any(|p| p == id);
    v.push(if bar { (g::UNPIN, tr("Unpin from the bar"), Act::Unpin(id.into())) } else { (g::PIN, tr("Pin to the bar"), Act::Pin(id.into())) });
    let gone = match st.app(id).map_or(&Remove::No, |a| &a.remove) {
        Remove::No => vec![],
        // Steam asks by itself, and the list of Windows has a button of its own.
        Remove::Steam(_) => vec![(g::DELETE, tr("Uninstall…"), Act::Uninstall(id.into()))],
        Remove::List => vec![(g::DELETE, tr("Uninstall…"), Act::Url("ms-settings:appsfeatures".into()))],
        Remove::Package(_) | Remove::Entry(_) => vec![(g::DELETE, tr("Uninstall…"), Act::Open(What::Menu(Menu::Uninstall(id.into()))))],
    };
    [run, v, gone]
}
/// After something was pinned or unpinned, with the results still on the screen.
pub fn pins_changed(st: &mut State) {
    let more: Vec<_> = st.results.iter().map(|h| if let Act::Launch(id) = &h.act { Some(with_app(st, id).concat()) } else { None }).collect();
    for (h, more) in st.results.iter_mut().zip(more) {
        h.more = more.unwrap_or(std::mem::take(&mut h.more));
    }
}
pub fn file_hit(f: &smooth_platform::files::Hit) -> Hit {
    let dir = std::path::Path::new(&f.path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut h = hit(&f.name, &dir, IconRef::File(f.path.clone()), if f.folder { tr("Folder") } else { tr("File") }, Act::Url(f.path.clone()), 60);
    h.more = file_actions(&f.path, f.folder);
    h
}

pub fn open_action(st: &State, path: &str, folder: bool) -> Act {
    if folder && st.cfg.search.arke.configured() {
        Act::OpenFolder(path.into())
    } else {
        Act::Url(path.into())
    }
}

pub fn file_hit_for(st: &State, f: &smooth_platform::files::Hit) -> Hit {
    let mut h = file_hit(f);
    h.act = open_action(st, &f.path, f.folder);
    h.more = actions(st, &f.path, f.folder);
    h
}
pub fn actions(st: &State, path: &str, folder: bool) -> Vec<(char, &'static str, Act)> {
    let mut v = file_actions(path, folder);
    if st.cfg.search.files {
        if folder {
            let title = if crate::workspace::pinned(&st.cfg.search, path) { tr("Unpin workspace") } else { tr("Pin workspace") };
            v.insert(2, (g::PIN, title, Act::PinWorkspace(path.into())));
        } else {
            v.insert(1, (g::PICTURE, tr("Quick preview"), Act::QuickPreview(path.into())));
            if !st.within.is_empty() {
                v.insert(3, (g::PIN, tr("File group"), Act::Open(What::Menu(Menu::FileGroups(path.into())))));
            }
        }
    }
    if !folder && st.cfg.search.arke.configured() {
        v.push((g::FOLDER, tr("Locate in Arke"), Act::LocateArke(path.into())));
    }
    v
}
pub fn file_actions(path: &str, folder: bool) -> Vec<(char, &'static str, Act)> {
    let action = if folder { (g::SEARCH, tr("Search in this folder"), Act::SearchHere(path.into())) } else { (g::LOCK, tr("Check file usage"), Act::FileUsage(path.into())) };
    vec![(g::FOLDER, tr("Show in folder"), Act::Reveal(path.into())), action, (g::COPY, tr("Copy the path"), Act::Copy(path.into()))]
}

pub const PROJECT_TYPES: &[FileKind] = &[FileKind::All, FileKind::Excel, FileKind::Word, FileKind::Pdf, FileKind::Image, FileKind::Folder];
pub const FILE_TYPES: &[FileKind] = &[FileKind::All, FileKind::Excel, FileKind::Word, FileKind::Pdf, FileKind::Image];

pub fn needs_files(st: &State) -> bool {
    if !st.within.is_empty() {
        return st.cfg.search.files;
    }
    let q = st.draft(Field::Search).trim();
    st.cfg.search.files && matches!(st.scope, Scope::All | Scope::Folders | Scope::Files) && !q.is_empty() && (st.cfg.search.global_files || q.chars().count() >= 2)
}

fn command_score(q: &str, label: &str, english: &str, act: &Act) -> Option<i32> {
    // Session commands run immediately on Enter. Never add pronunciation aliases to them.
    let score = if matches!(act, Act::Session(_)) { search::text_score } else { search::score };
    score(q, label).max(score(q, english))
}

/// Everything that can be answered at once. Files arrive later, from `file_hit`.
pub fn results(st: &State, query: &str) -> Vec<Hit> {
    let q = query.trim();
    if let Some(project) = st.within.last() {
        if !st.cfg.search.files {
            return vec![];
        }
        // The scoped backend has already ranked and limited this one directory tree.
        // No recent items, global hits, commands or app actions may slip into it.
        return crate::workspace::results(st, &project.root, q);
    }
    if q.is_empty() {
        return vec![];
    }
    let mut v = vec![];
    if let Some(x) = calc::eval(q, smooth_platform::util::decimal_comma()) {
        let s = calc::show(x);
        v.push(hit(&s, q, IconRef::Glyph(g::CALC), tr("Result"), Act::Copy(s.replace(' ', "")), 1000));
    }
    if let Some(s) = quickadd::timer(q) {
        v.push(hit(&format!("{} {}", tr("Timer"), smooth_core::i18n::exact(s)), "", IconRef::Glyph(g::TIMER), tr("Command"), Act::Timer(s), 990));
    }
    if let Some((name, url)) = (!crate::privacy::ENABLED).then(|| search::shortcut(q)).flatten() {
        let words: Vec<&str> = q.split_whitespace().collect();
        v.push(hit(&format!("{}: {}", name, words[1..].join(" ")), "", IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(url), 950));
    }
    for a in &st.apps {
        let portable = a.id == a.target && a.id.contains(":\\");
        let stem = portable.then(|| std::path::Path::new(&a.name).file_stem()?.to_str()).flatten();
        let score = search::score(q, stem.filter(|s| s.eq_ignore_ascii_case(q)).unwrap_or(&a.name));
        if let Some(s) = score {
            // Something already open or pinned is more likely to be meant.
            let known = st.tasks.iter().any(|t| t.id == a.id) as i32 * 25;
            let mut app = app_hit(st, &a.id, s + known);
            if portable {
                app.sub = a.target.clone();
            }
            v.push(app);
        }
    }
    let commands: [(&'static str, char, Act); 13] = [
        ("Settings", g::SETTINGS, Act::Open(What::Settings(Page::General))),
        ("Lock", g::LOCK, Act::Session(Session::Lock)),
        ("Sleep", g::MOON, Act::Session(Session::Sleep)),
        ("Restart", g::RESTART, Act::Session(Session::Restart)),
        ("Shut down", g::POWER, Act::Session(Session::ShutDown)),
        ("Sign out", g::SIGN_OUT, Act::Session(Session::SignOut)),
        ("Focus", g::FOCUS, Act::Focus),
        ("Quick settings", g::SETTINGS, Act::Open(What::Quick(Quick::Main))),
        ("Screenshot", g::PICTURE, Act::Url("ms-screenclip:".into())),
        ("Clipboard", g::STASH, Act::Open(What::Clips)),
        ("Colour picker", g::PICKER, Act::ColorPicker),
        ("Task Manager", g::SPEED, Act::Url("taskmgr.exe".into())),
        ("Weather", g::SUN, Act::Open(What::Weather)),
    ];
    for (name, glyph, act) in commands {
        if matches!(&act, Act::Open(p) if !crate::privacy::allow_panel(p)) || (name == "Weather" && st.weather.is_none()) {
            continue;
        }
        if let Some(s) = command_score(q, tr(name), name, &act) {
            v.push(hit(tr(name), smooth_core::APP, IconRef::Glyph(glyph), tr("Command"), act, s - 30));
        }
    }
    for (name, url, glyph) in PAGES {
        if let Some(s) = search::score(q, tr(name)).max(search::score(q, name)) {
            v.push(hit(tr(name), tr("Windows settings"), IconRef::Glyph(*glyph), tr("Settings"), Act::Url(url.to_string()), s - 45));
        }
    }
    for w in &st.wins {
        if q.chars().count() >= 2 || !q.is_ascii() {
            if let Some(s) = search::score(q, &w.title).filter(|s| *s > 100) {
                let id = st.owner.get(&w.hwnd).cloned().unwrap_or_default();
                v.push(hit(&w.title, &st.app_name(&id), IconRef::App(id), tr("Open window"), Act::Window(w.hwnd), s - 70));
            }
        }
    }
    if !crate::privacy::ENABLED {
        if let Some(u) = search::as_url(q) {
            v.push(hit(q, tr("Open in the browser"), IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(u), 940));
        }
        let e = st.cfg.search.engine;
        v.push(hit(q, &tr("Search with {}").replace("{}", e.name()), IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(e.url(q)), 40));
    }
    if st.cfg.search.files && matches!(st.scope, Scope::All | Scope::Folders | Scope::Files) {
        let mut seen = std::collections::HashSet::new();
        let mut directories = std::collections::HashSet::new();
        if st.scope == Scope::All {
            // A desktop executable can also arrive as a file result.
            for h in &v {
                if let Act::Launch(id) = &h.act {
                    if id.contains(":\\") {
                        seen.insert(id.to_lowercase());
                    }
                }
            }
        }
        let mut add = |file: &smooth_platform::files::Hit, score: i32| {
            if (st.scope == Scope::Folders && !file.folder) || (st.scope == Scope::Files && (file.folder || !st.file_kind.allows(file))) {
                return;
            }
            let key = file.path.to_lowercase();
            // An actual folder wins over a recent-file suggestion or an app
            // with the same path. Never probe the disk on the input thread.
            if file.folder && directories.insert(key.clone()) && seen.contains(&key) {
                v.retain(|h| match &h.act {
                    Act::Launch(id) | Act::Url(id) => id.to_lowercase() != key,
                    _ => true,
                });
                seen.remove(&key);
            }
            if seen.insert(key) {
                let mut h = file_hit_for(st, file);
                h.score = score;
                v.push(h);
            }
        };
        if st.scope != Scope::Files {
            for root in &st.cfg.search.workspaces {
                if smooth_platform::files::local::Query::project("", root, FileKind::All).empty() {
                    continue;
                }
                if let Some(name) = std::path::Path::new(root).file_name().and_then(|p| p.to_str()) {
                    if let Some(score) = search::score(q, name) {
                        add(&smooth_platform::files::Hit { name: name.into(), path: root.clone(), folder: true }, score + 75);
                    }
                }
            }
            for (folder, score) in smooth_platform::files::projects::matching(&st.projects, q) {
                add(folder, score);
            }
        }
        if st.cfg.search.recent && st.scope != Scope::Folders && (q.chars().count() >= 2 || !q.is_ascii()) {
            for (name, path) in &st.recent {
                if let Some(score) = search::score(q, name) {
                    add(&smooth_platform::files::Hit { name: name.clone(), path: path.clone(), folder: false }, (score / 2 + 45).clamp(80, 630));
                }
            }
        }
        let local = smooth_platform::files::local::Query::new(q);
        for f in &st.indexed {
            let score = local.score(f).unwrap_or(100);
            add(f, score);
        }
        // Use the same ranking, path de-duplication and type restrictions
        // regardless of whether local results or the external reply arrived first.
        for f in &st.workspace.extra {
            if let Some(score) = local.score(f) {
                add(f, score);
            }
        }
        if st.scope == Scope::All && !directories.is_empty() {
            v.retain(|hit| match &hit.act {
                Act::Launch(id) => !st.app(id).is_some_and(|a| directories.contains(&a.target.to_lowercase())),
                _ => true,
            });
        }
    }
    v.retain(|h| match st.scope {
        Scope::All => true,
        Scope::Windows => matches!(h.act, Act::Window(_)),
        Scope::Apps => matches!(h.act, Act::Launch(_)),
        Scope::Files | Scope::Folders => matches!(h.icon, IconRef::File(_)),
    });
    sort(&mut v);
    v
}
pub fn scopes(st: &State) -> &'static [Scope] {
    if st.cfg.search.files {
        &[Scope::All, Scope::Apps, Scope::Windows, Scope::Folders, Scope::Files]
    } else {
        &[Scope::All, Scope::Apps, Scope::Windows]
    }
}
fn sort(v: &mut [Hit]) {
    // Keep project ranking and modification order stable for equal file scores.
    let tie = |h: &Hit| if matches!(h.icon, IconRef::File(_)) { usize::MAX } else { h.title.len() };
    v.sort_by_key(|h| (std::cmp::Reverse(h.score), tie(h)));
}
#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> State {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        let mut st = State::new(Default::default(), look);
        st.apps = ["Notepad", "Notion", "Steam", "Calculator"].iter().map(|n| smooth_platform::apps::App { id: n.to_lowercase(), name: n.to_string(), ..Default::default() }).collect();
        st
    }
    #[test]
    fn session_commands_do_not_gain_pinyin_aliases() {
        for (abbr, label, english, session) in [
            ("gj", "关机", "Shut down", Session::ShutDown),
            ("cq", "重启", "Restart", Session::Restart),
            ("zx", "注销", "Sign out", Session::SignOut),
            ("sd", "锁定", "Lock", Session::Lock),
            ("sm", "睡眠", "Sleep", Session::Sleep),
        ] {
            let score = |q| command_score(q, label, english, &Act::Session(session));
            assert_eq!(score(abbr), None);
            assert!(score(label).is_some() && score(english).is_some());
        }
        assert!(command_score("sz", "设置", "Settings", &Act::Open(What::Settings(Page::General))).is_some());
    }
    #[test]
    fn directory_wins_over_recent_files_and_uses_arke_even_without_auto_search() {
        let mut st = state();
        let parsed = smooth_core::config::Config::parse(
            r"[search]
project_roots = ['D:/', 'D:/Docs/']
workspaces = ['D:\Docs\成本\']",
        );
        assert_eq!(parsed.search.project_roots, [r"D:\", r"D:\Docs"]);
        assert_eq!(parsed.search.workspaces, [r"D:\Docs\成本"]);
        st.cfg.search.files = true;
        st.cfg.search.recent = true;
        st.cfg.search.arke.path = r"D:\tools\arke.exe".into();
        st.cfg.search.arke.sha256 = "a".repeat(64);
        st.cfg.search.auto_arke = false;
        let path = r"D:\Docs\成本";
        st.recent.push(("成本".into(), path.into()));
        st.indexed.push(smooth_platform::files::Hit { name: "成本".into(), path: path.into(), folder: true });
        let all = results(&st, "成本");
        assert_eq!(all.iter().filter(|h| matches!(&h.icon,IconRef::File(p) if p==path)).count(), 1);
        assert!(all.iter().any(|h| matches!(&h.act,Act::OpenFolder(p) if p==path)));
    }
    #[test]
    fn project_mode_excludes_every_other_source_even_for_identical_queries() {
        let mut st = state();
        st.cfg.search.files = true;
        st.cfg.search.global_files = false;
        st.cfg.search.recent = true;
        st.recent = vec![("预算.xlsx".into(), r"D:\其他\预算.xlsx".into())];
        st.within.push(ProjectScope { root: r"D:\项目 A".into(), previous: Default::default(), scope: Scope::Folders, kind: FileKind::All });
        for (dir, name, folder) in [
            ("项目 A", "预算.XLSM", false),
            ("项目 A", "预算.pdf", false),
            ("项目 AB", "预算.xlsx", false),
            ("其他", "预算.xlsx", false),
            (r"项目 A\资料", "预算.xlsx", false),
            ("项目 A", "预算文件夹", true),
        ] {
            st.indexed.push(smooth_platform::files::Hit { name: name.into(), path: format!(r"D:\{dir}\{name}"), folder });
        }
        assert!(needs_files(&st));
        assert_eq!(results(&st, "").len(), 4);
        assert!(results(&st, "notepad").is_empty());
        assert!(results(&st, "1+2").is_empty());
        assert!(results(&st, r"D:\其他\预算").is_empty());
        st.file_kind = FileKind::Excel;
        let found = results(&st, "预算");
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|h| h.more.iter().any(|a| matches!(&a.2,Act::FileUsage(path) if path.starts_with(r"D:\项目 A\")))));
        st.file_kind = FileKind::Folder;
        let found = results(&st, "预算");
        assert_eq!(found.len(), 1);
        assert!(found[0].more.iter().any(|a| matches!(&a.2, Act::SearchHere(_))));
        assert!(!found[0].more.iter().any(|a| matches!(&a.2, Act::FileUsage(_))));
        st.cfg.search.files = false;
        assert!(!needs_files(&st));
        assert!(results(&st, "预算").is_empty());
    }

    #[test]
    fn filter_files_tab_before_merging_recent_items() {
        let mut st = state();
        st.cfg.search.files = true;
        st.scope = Scope::Files;
        st.file_kind = FileKind::Pdf;
        st.cfg.search.recent = true;
        st.recent = vec![("报告.docx".into(), r"D:\old\报告.docx".into())];
        for name in ["报告.PDF", "报告.jpg", "报告.pdf.exe"] {
            st.indexed.push(smooth_platform::files::Hit { name: name.into(), path: format!(r"D:\Demo\{name}"), folder: false });
        }
        let hits = results(&st, "报告");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "报告.PDF");
    }

    #[test]
    fn mixed_case_portable_app_precedes_archives_and_is_not_repeated() {
        let mut st = state();
        let path = r"C:\Desktop\geek.exe";
        st.apps.push(smooth_platform::apps::App { id: path.into(), name: "geek.exe".into(), target: path.into(), ..Default::default() });
        st.indexed.push(smooth_platform::files::Hit { name: "geek_1.zip".into(), path: r"C:\Downloads\geek_1.zip".into(), folder: false });
        st.indexed.push(smooth_platform::files::Hit { name: "geek.exe".into(), path: path.to_ascii_uppercase(), folder: false });
        for q in ["geek", "geeK", "GEEK", "GeEk", "GEEK.EXE"] {
            for scope in [Scope::All, Scope::Apps] {
                st.scope = scope;
                let hits = results(&st, q);
                assert!(matches!(&hits[0].act, Act::Launch(id) if id == path));
                assert_eq!(hits.iter().filter(|h| h.title == "geek.exe" && h.kind != tr("Web")).count(), 1);
            }
            st.scope = Scope::Files;
            assert!(results(&st, q).iter().any(|h| h.title == "geek.exe"));
        }
    }
    #[test]
    fn the_obvious_answer_comes_first() {
        let st = state();
        let first = |q: &str| results(&st, q)[0].title.clone();
        assert_eq!(first("notep"), "Notepad");
        assert_eq!(first("2+2*3"), "8");
        assert_eq!(first("timer 10"), "Timer 10m");
        assert_eq!(first("таймер 10"), "Timer 10m");
        assert_eq!(first("таймер 1ч 30м"), "Timer 1h 30m");
        assert_eq!(first("shut"), "Shut down");
        if crate::privacy::ENABLED {
            assert!(results(&st, "yt lofi beats").is_empty());
            assert!(results(&st, "rust-lang.org").is_empty());
            assert!(results(&st, "how tall is the eiffel tower").is_empty());
        } else {
            assert_eq!(first("yt lofi beats"), "YouTube: lofi beats");
            assert_eq!(first("rust-lang.org"), "rust-lang.org");
            assert_eq!(first("how tall is the eiffel tower"), "how tall is the eiffel tower");
        }
        assert!(results(&st, "  ").is_empty());
    }
    #[test]
    fn pinning_from_the_results_can_be_taken_back() {
        let mut st = state();
        st.results = results(&st, "notep");
        let can = |st: &State, on: bool| st.results[0].more.iter().any(|m| matches!(&m.2, Act::StartPin(id, x) if id == "notepad" && *x == on));
        assert!(can(&st, true) && !can(&st, false));
        st.cfg.bar.start_pins = Some(vec!["notepad".into()]);
        pins_changed(&mut st);
        assert!(can(&st, false) && !can(&st, true));
        assert!(st.results.iter().filter(|h| !matches!(h.act, Act::Launch(_))).all(|h| h.more.is_empty()));
    }
    #[test]
    fn an_app_can_be_found_and_removed() {
        let mut st = state();
        let what = |st: &State, id: &str| with_app(st, id).concat().iter().map(|m| m.1).collect::<Vec<_>>();
        let (at, off) = ("Open file location", "Uninstall…");
        assert!(![at, off].iter().any(|t| what(&st, "notepad").contains(t)));
        (st.apps[0].target, st.apps[0].remove) = (r"C:\Notes\n.exe".into(), Remove::Entry(Default::default()));
        assert!([at, off].iter().all(|t| what(&st, "notepad").contains(t)));
        // Nothing goes without a question.
        assert!(with_app(&st, "notepad")[2].iter().all(|m| matches!(&m.2, Act::Open(What::Menu(Menu::Uninstall(id))) if id == "notepad")));
        (st.apps[1].id, st.apps[1].place) = ("Notion_x!App".into(), r"C:\Apps\Notion".into());
        assert!([at, "App settings"].iter().all(|t| what(&st, "Notion_x!App").contains(t)));
        assert!(what(&st, r"D:\tool.exe").contains(&at));
    }
    /// Reads the sources, so that no text of the interface is forgotten.
    #[test]
    fn everything_has_a_translation() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for f in std::fs::read_dir(dir).unwrap().flatten() {
                if f.path().is_dir() {
                    walk(&f.path(), out);
                } else if f.path().extension().is_some_and(|e| e == "rs") {
                    let s = std::fs::read_to_string(f.path()).unwrap();
                    out.extend(s.split("tr(\"").skip(1).filter_map(|t| Some(t[..t.find("\")")?].to_string())));
                }
            }
        }
        let mut all: Vec<String> = PAGES.iter().map(|p| p.0.to_string()).collect();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        all.retain(|t| !t.contains("\").skip"));
        assert!(all.len() > 300);
        let missing: Vec<_> = all.iter().filter(|t| !smooth_core::i18n::known(t)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
    #[cfg(feature = "privacy")]
    #[test]
    fn private_search_finds_local_project_names_but_not_history_or_file_contents() {
        use smooth_platform::files::projects;
        // The normal Windows temp folder is under hidden AppData, which
        // the project walker deliberately does not enter.
        let base = std::env::current_dir().unwrap().join(format!("smooth-project-{}-{}", std::process::id(), smooth_platform::util::now()));
        let project = "2026-12-5 青云山铜矿项目";
        let sub = base.join(project);
        std::fs::create_dir(&base).unwrap();
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("report.txt"), "body-canary").unwrap();
        let mut st = state();
        st.cfg.search.project_roots = vec![base.to_string_lossy().into_owned()];
        st.cfg.restrict_to_local();
        st.projects = projects::collect(&st.cfg.search.project_roots);
        st.recent.push(("history-canary.xlsx".into(), "history-canary.xlsx".into()));
        std::fs::remove_file(sub.join("report.txt")).unwrap();
        std::fs::remove_dir(sub).unwrap();
        std::fs::remove_dir(base).unwrap();
        assert_eq!(st.projects.len(), 1);
        for input in ["青云山铜矿项目", "云山铜矿", "qystkxm", "QYSTKXM"] {
            assert_eq!(results(&st, input).first().map(|h| h.title.as_str()), Some(project), "{input}");
        }
        for input in ["history-canary", "body-canary"] {
            assert!(results(&st, input).is_empty());
        }
    }
    #[cfg(feature = "privacy")]
    #[test]
    fn private_search_never_offers_a_browser_for_queries_or_shortcuts() {
        for text in ["local project", "gh private project", "maps sensitive place", "yt test", "wiki test", "https://example.org", "example.org"] {
            assert!(!results(&state(), text).iter().any(|h| matches!(&h.act, Act::Url(u) if u.starts_with("http"))), "{text}");
        }
    }

    #[cfg(not(feature = "privacy"))]
    #[test]
    fn the_web_is_always_an_option() {
        assert!(results(&state(), "zzzz").iter().any(|h| matches!(&h.act, Act::Url(u) if u.contains("zzzz"))));
    }
    #[test]
    fn win_search_combines_sources_without_hiding_distinct_projects() {
        use smooth_platform::files::projects::Project;
        let mut st = state();
        let name = "2026-12-5 青云山铜矿项目";
        for root in ["A", "B"] {
            st.projects.push(Project::new(name.into(), format!(r"D:\{root}\{name}")));
        }
        st.indexed.push(st.projects[0].hit.clone());
        st.recent.push(("青云山铜矿项目.xlsx".into(), r"D:\A\青云山铜矿项目.xlsx".into()));
        let found = results(&st, "青云山铜矿项目");
        assert_eq!(found[0].title, name);
        assert_ne!(found[0].sub, found[1].sub);
        st.scope = Scope::Folders;
        assert_eq!(results(&st, "青云山铜矿项目").len(), 2);
        st.indexed.clear();
        assert_eq!(results(&st, "qystkxm").len(), 2);
        st.scope = Scope::Files;
        assert_eq!(results(&st, "青云山")[0].title, "青云山铜矿项目.xlsx");
        st.scope = Scope::Apps;
        assert!(results(&st, "青云山").is_empty());
        st.scope = Scope::All;
        st.cfg.search.files = false;
        assert!(!results(&st, "青云山").iter().any(|h| matches!(h.icon, IconRef::File(_))));
    }
    #[test]
    fn local_files_preserve_both_directories_and_actions() {
        let mut st = state();
        for (folder, name, parent) in
            [(false, "随记草稿.docx", r"C:\Docs"), (true, "随记目录", r"D:\Notes"), (false, "随记.txt", r"D:\Notes"), (false, "随记.txt", r"C:\Docs"), (false, "随记.txt", r"c:\DOCS")]
        {
            st.indexed.push(smooth_platform::files::Hit { name: name.into(), path: format!(r"{parent}\{name}"), folder });
        }
        let all = results(&st, "随记");
        assert_eq!(all.iter().filter(|h| h.kind == tr("Web")).count(), usize::from(!crate::privacy::ENABLED));
        assert_eq!(all.iter().filter(|h| matches!(h.icon, IconRef::File(_))).count(), 4);
        assert_eq!(all[0].title, "随记.txt");
        assert_ne!(all[0].sub, all[1].sub);
        assert!(matches!(&all[0].act, Act::Url(s) if s == r"D:\Notes\随记.txt"));
        assert!(matches!(&all[0].more[0].2, Act::Reveal(s) if s == r"D:\Notes\随记.txt"));
        st.scope = Scope::Files;
        assert_eq!(results(&st, "随记").len(), 3);
        st.scope = Scope::Folders;
        assert_eq!(results(&st, "随记").len(), 1);
    }
    #[test]
    fn file_search_works_for_a_single_character_and_obeys_preferences() {
        let mut st = state();
        st.drafts.insert(Field::Search, smooth_core::edit::TextBox::new("铜"));
        for scope in [Scope::Files, Scope::Folders, Scope::All, Scope::Windows, Scope::Apps] {
            st.scope = scope;
            assert_eq!(needs_files(&st), matches!(scope, Scope::Files | Scope::Folders | Scope::All));
        }
        st.scope = Scope::All;
        st.cfg.search.files = false;
        assert!(!needs_files(&st));
        st.cfg.search.files = true;
        st.cfg.search.global_files = false;
        assert!(!needs_files(&st));
        st.drafts.insert(Field::Search, smooth_core::edit::TextBox::new("铜价"));
        assert!(needs_files(&st));
    }
    #[test]
    fn refresh_drops_uninstalled_apps_and_keeps_files() {
        let mut st = state();
        st.indexed.push(smooth_platform::files::Hit { name: "notepad.txt".into(), path: r"C:\notes.txt".into(), folder: false });
        st.apps.retain(|a| a.id != "notepad");
        let after = results(&st, "notep");
        assert!(!after.iter().any(|h| matches!(&h.act, Act::Launch(id) if id == "notepad")));
        assert!(after.iter().any(|h| matches!(&h.icon, IconRef::File(p) if p == r"C:\notes.txt")));
    }
}
