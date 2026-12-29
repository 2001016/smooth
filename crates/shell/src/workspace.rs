//! Project bookmarks, scoped groups and opt-in local file lookups.
use crate::state::{Field, FileKind, Scope, State};
use smooth_core::config::{LocalTool, SearchCfg};
use smooth_core::i18n::tr;
use smooth_platform::{
    bridge::{self, Error, Tool},
    files::{local::Query, Hit},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::{collections::HashSet, path::Path};

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    #[default]
    Ranked,
    Subfolder,
    Format,
    Star,
    Todo,
}
impl Group {
    pub const ALL: [Self; 5] = [Self::Ranked, Self::Subfolder, Self::Format, Self::Star, Self::Todo];
    pub fn id(self) -> u8 {
        match self {
            Self::Star => 1,
            Self::Todo => 2,
            _ => 0,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Ranked => tr("Relevance"),
            Self::Format => tr("By file type"),
            Self::Subfolder => tr("By subfolder"),
            Self::Star => tr("Starred files"),
            Self::Todo => tr("To review"),
        }
    }
}

pub const DELAY_MS: u64 = 320;

/// The global box can supplement its own index from configured local project
/// roots and pinned workspaces only. A breadcrumb always narrows that scope.
fn roots(st: &State) -> Vec<String> {
    if let Some(project) = st.within.last() {
        return vec![project.root.clone()];
    }
    let cfg = &st.cfg.search;
    let mut roots = Vec::<String>::new();
    for path in cfg.workspaces.iter().chain(&cfg.project_roots).take(32) {
        let path = path.trim_end_matches('\\');
        if Query::project("", path, FileKind::All).empty() || roots.iter().any(|r| r.eq_ignore_ascii_case(path)) {
            continue;
        }
        roots.push(path.to_owned());
    }
    roots
}

pub struct Lookup {
    tool: LocalTool,
    roots: Vec<String>,
    query: String,
    kind: FileKind,
    files_only: bool,
    automatic: bool,
}
impl Lookup {
    pub fn plan(st: &State, automatic: bool) -> Option<Self> {
        let cfg = &st.cfg.search;
        if !cfg.files
            || !cfg.arke.configured()
            || st.workspace.group.id() != 0
            || !matches!(st.scope, Scope::All | Scope::Files | Scope::Folders)
            || (automatic && !cfg.auto_arke)
            || (!automatic && st.within.is_empty())
        {
            return None;
        }
        let q = st.draft(Field::Search).trim();
        if automatic
            && (!bridge::plain_name(q)
                || q.chars().count() > 96
                || (q.is_ascii() && q.chars().filter(|c| c.is_alphanumeric()).count() < 2)
                || q.split_whitespace().any(|word| word.len() > 32 && word.bytes().all(|b| b.is_ascii_alphanumeric())))
        {
            return None;
        }
        let roots = roots(st);
        if roots.is_empty() {
            return None;
        }
        Some(Self {
            tool: cfg.arke.clone(),
            roots,
            query: q.to_string(),
            kind: if st.scope == Scope::Folders { FileKind::Folder } else { st.file_kind },
            files_only: st.scope == Scope::Files,
            automatic: cfg.auto_arke,
        })
    }
    pub fn run(self, stop: &AtomicBool) -> Result<bridge::Search, Error> {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        if self.automatic {
            bridge::search_folders(&self.tool.path, &self.tool.sha256, &self.roots, &self.query, self.kind, self.files_only, stop)
        } else {
            bridge::search(&self.tool.path, &self.tool.sha256, &self.roots[0], &self.query, self.kind)
        }
    }
}

#[derive(Default)]
pub struct Workspace {
    pub group: Group,
    pub parents: Vec<Group>,
    pub generation: u64,
    pub pending: bool,
    pub notice: Option<&'static str>,
    pub(crate) extra: Vec<Hit>,
    pub scheduled: bool,
    running: Option<(u64, Arc<AtomicBool>)>,
    queued: Option<Lookup>,
    automatic: bool,
}
impl Workspace {
    // Keep only the latest settled text while an older API call drains.
    pub fn enqueue(&mut self, lookup: Lookup) {
        self.scheduled = false;
        self.pending = true;
        self.notice = None;
        self.automatic = lookup.automatic;
        self.queued = Some(lookup);
    }
    pub fn next_lookup(&mut self) -> Option<(u64, Lookup, Arc<AtomicBool>)> {
        if self.running.is_some() {
            return None;
        }
        let request = self.queued.take()?;
        let stop = Arc::new(AtomicBool::new(false));
        self.running = Some((self.generation, stop.clone()));
        Some((self.generation, request, stop))
    }
    pub fn cancel(&mut self) {
        self.scheduled = false;
        self.queued = None;
        self.automatic = false;
        if let Some((_, stop)) = &self.running {
            stop.store(true, Ordering::Relaxed);
        }
        self.generation = self.generation.wrapping_add(1);
        self.extra.clear();
        self.pending = false;
        self.notice = None;
    }
    pub fn enter(&mut self) {
        self.parents.push(std::mem::take(&mut self.group));
        self.cancel();
    }
    pub fn leave(&mut self) {
        self.group = self.parents.pop().unwrap_or_default();
        self.cancel();
    }
    pub fn reset(&mut self) {
        self.cancel();
        self.parents.clear();
        self.group = Group::Ranked;
    }
    pub fn finish(&mut self, generation: u64, result: Result<bridge::Search, Error>) -> bool {
        if self.running.as_ref().is_some_and(|(g, _)| *g == generation) {
            self.running = None;
        }
        if self.generation != generation || !self.pending {
            return false;
        }
        self.pending = false;
        match result {
            Ok(s) => {
                self.notice = Some(if s.more { tr("Arke · partial results") } else { tr("Arke · complete") });
                self.extra = s.hits;
            }
            Err(e) => {
                self.notice = Some(if self.automatic && e != Error::Changed { tr("Arke unavailable · local results") } else { explain(e) });
            }
        }
        true
    }
}
pub fn explain(e: Error) -> &'static str {
    match e {
        Error::Changed => tr("Program changed. Select it again in Settings."),
        Error::InvalidPath => tr("Choose a local file with its original name."),
        Error::Unavailable => tr("Open Arke first."),
        Error::UnsupportedQuery => tr("Use plain file names only."),
        Error::Timeout => tr("The local tool timed out."),
        Error::Busy => tr("The local tool is busy."),
        Error::Unconfigured => tr("Choose the program in Settings first."),
        Error::Failed => tr("That did not work"),
    }
}
pub fn binding(cfg: &mut SearchCfg, tool: Tool) -> &mut LocalTool {
    match tool {
        Tool::Arke => &mut cfg.arke,
        Tool::Argus => &mut cfg.argus,
    }
}
pub fn pinned(cfg: &SearchCfg, root: &str) -> bool {
    cfg.workspaces.iter().any(|p| p.eq_ignore_ascii_case(root))
}
pub fn pin(cfg: &mut SearchCfg, root: String) {
    if pinned(cfg, &root) {
        cfg.workspaces.retain(|s| !s.eq_ignore_ascii_case(&root))
    } else if cfg.workspaces.len() < 10 && !Query::project("", &root, FileKind::All).empty() {
        cfg.workspaces.push(root)
    }
}
pub fn mark(cfg: &mut SearchCfg, path: String, id: u8) {
    cfg.grouped_files.retain(|(p, _)| !p.eq_ignore_ascii_case(&path));
    if matches!(id, 1 | 2) && cfg.grouped_files.len() < 512 {
        cfg.grouped_files.push((path, id))
    }
}
pub fn grouped(cfg: &SearchCfg, path: &str) -> u8 {
    cfg.grouped_files.iter().find(|(p, _)| p.eq_ignore_ascii_case(path)).map_or(0, |p| p.1)
}
/// A saved reference is used only when still inside the chosen root and still a regular local file.
pub fn saved(entries: Vec<(String, u8)>, root: &str, q: &str, kind: FileKind, id: u8) -> Vec<Hit> {
    let filter = Query::project(q, root, kind);
    if filter.empty() || !matches!(id, 1 | 2) {
        return vec![];
    }
    entries
        .into_iter()
        .filter(|(_, g)| *g == id)
        .take(512)
        .filter_map(|(path, _)| {
            let name = Path::new(&path).file_name()?.to_str()?.to_owned();
            let hit = Hit { path, name, folder: false };
            filter.score(&hit)?;
            smooth_platform::file_usage::ordinary_file(&hit.path).then_some(hit)
        })
        .collect()
}
fn bucket(root: &str, f: &Hit, mode: Group) -> String {
    match mode {
        Group::Subfolder => {
            let p = Path::new(&f.path);
            p.parent().and_then(|d| d.components().nth(Path::new(root).components().count())).map_or_else(|| tr("Project root").into(), |s| s.as_os_str().to_string_lossy().into_owned())
        }
        Group::Format if f.folder => tr("Folder").into(),
        Group::Format => Path::new(&f.name).extension().and_then(|s| s.to_str()).map_or_else(|| tr("File").into(), |s| s.to_uppercase()),
        _ => String::new(),
    }
}
pub fn results(st: &State, root: &str, q: &str) -> Vec<crate::state::Hit> {
    let filter = Query::project(q, root, st.file_kind);
    if filter.empty() {
        return vec![];
    }
    let view = st.workspace.group;
    let mut seen = HashSet::new();
    let mut out: Vec<_> = st
        .indexed
        .iter()
        .chain(&st.workspace.extra)
        .filter(|f| filter.score(f).is_some() && (view.id() == 0 || grouped(&st.cfg.search, &f.path) == view.id()) && seen.insert(f.path.to_lowercase()))
        .map(|f| (bucket(root, f, view), f))
        .collect();
    if matches!(view, Group::Subfolder | Group::Format) {
        out.sort_by_cached_key(|(label, _)| label.to_lowercase())
    }
    out.into_iter()
        .map(|(label, f)| {
            let mut h = crate::search::file_hit_for(st, f);
            if !label.is_empty() {
                let relative = Path::new(&h.sub).strip_prefix(root).ok().and_then(|p| p.to_str()).unwrap_or(&h.sub);
                h.sub = if relative.is_empty() || relative == label { label } else { format!("{label}  ·  {relative}") };
            }
            h
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_and_virtual_groups_survive_round_trip() {
        let mut cfg = smooth_core::config::Config::default();
        let root = r"D:\示例\预算";
        pin(&mut cfg.search, root.into());
        assert!(pinned(&cfg.search, root));
        let p = format!(r"{root}\成本.xlsx");
        mark(&mut cfg.search, p.clone(), 1);
        mark(&mut cfg.search, p.clone(), 2);
        assert_eq!(cfg.search.grouped_files.len(), 1);
        assert_eq!(grouped(&cfg.search, &p), 2);
        pin(&mut cfg.search, root.into());
        assert!(cfg.search.workspaces.is_empty());
        mark(&mut cfg.search, p.clone(), 0);
        assert_eq!(grouped(&cfg.search, &p), 0);
    }
    #[test]
    fn late_arke_reply_cannot_restore_previous_query() {
        let mut w = Workspace { pending: true, group: Group::Todo, ..Default::default() };
        w.enter();
        assert_eq!(w.group, Group::Ranked);
        w.pending = true;
        assert!(!w.finish(0, Err(Error::Failed)));
        assert!(w.pending);
        assert!(w.finish(w.generation, Ok(bridge::Search { hits: vec![], more: false })));
        w.leave();
        assert_eq!(w.group, Group::Todo);
        assert!(w.notice.is_none());
    }
    #[test]
    fn format_and_directory_are_independent() {
        let f = Hit { name: "模型.xlsm".into(), path: r"D:\工程\选矿\模型.xlsm".into(), folder: false };
        assert_eq!(bucket(r"D:\工程", &f, Group::Format), "XLSM");
        assert_eq!(bucket(r"D:\工程", &f, Group::Subfolder), "选矿");
    }

    fn ready() -> State {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: false, h24: true, language: "en", accent: None };
        let mut st = State::new(Default::default(), look);
        st.cfg.search.arke = LocalTool { path: r"C:\Local\arke.exe".into(), sha256: "a".repeat(64) };
        st.cfg.search.auto_arke = true;
        st.cfg.search.project_roots = vec![r"D:\Projects".into()];
        st.drafts.insert(Field::Search, smooth_core::edit::TextBox::new("成本"));
        st
    }

    #[test]
    fn automatic_names_are_scoped_and_require_the_setting() {
        let mut st = ready();
        st.cfg.search.auto_arke = false;
        assert!(Lookup::plan(&st, true).is_none());
        st.cfg.search.auto_arke = true;
        for q in ["", " ", "x", "content:secret", "*.docx", r"\\host\files", "https://site.cn", "3+4", "1/2", "abc@corp.com", "log\nfile"] {
            st.drafts.insert(Field::Search, smooth_core::edit::TextBox::new(q));
            assert!(Lookup::plan(&st, true).is_none(), "{q}");
        }
        st.drafts.insert(Field::Search, smooth_core::edit::TextBox::new("铜"));
        st.cfg.search.workspaces = vec![r"D:\projects\".into(), r"D:\extra".into(), r"\\host\share".into(), r"D:\.private".into()];
        st.scope = Scope::Folders;
        let plan = Lookup::plan(&st, true).unwrap();
        assert_eq!(plan.kind, FileKind::Folder);
        assert!(!plan.files_only);
        st.scope = Scope::Files;
        assert!(Lookup::plan(&st, true).unwrap().files_only);
        assert_eq!(plan.roots, [r"D:\projects", r"D:\extra"]);
        assert!(Lookup::plan(&st, false).is_none());
        for scope in [Scope::Windows, Scope::Apps] {
            st.scope = scope;
            assert!(Lookup::plan(&st, true).is_none());
        }
        st.scope = Scope::All;
        st.within.push(crate::state::ProjectScope { root: r"D:\only".into(), previous: Default::default(), kind: FileKind::All, scope: Scope::All });
        assert_eq!(Lookup::plan(&st, true).unwrap().roots, [r"D:\only"]);
        st.cfg.search.auto_arke = false;
        assert!(Lookup::plan(&st, false).is_some());
        st.cfg.search.auto_arke = true;
        for group in [Group::Star, Group::Todo] {
            st.workspace.group = group;
            assert!(Lookup::plan(&st, true).is_none());
        }
        st.workspace.group = Group::Ranked;
        st.cfg.search.files = false;
        assert!(Lookup::plan(&st, true).is_none());
        st.cfg.search.files = true;
        st.cfg.search.arke = Default::default();
        assert!(Lookup::plan(&st, true).is_none());
    }

    #[test]
    fn newest_request_waits_for_the_previous_worker_and_can_be_cancelled() {
        let mut st = ready();
        let first = Lookup::plan(&st, true).unwrap();
        st.workspace.enqueue(first);
        let (old, _, stop) = st.workspace.next_lookup().unwrap();
        for name in ["年度", "年度成本"] {
            st.workspace.cancel();
            st.drafts.insert(Field::Search, smooth_core::edit::TextBox::new(name));
            let request = Lookup::plan(&st, true).unwrap();
            st.workspace.enqueue(request);
            assert!(st.workspace.next_lookup().is_none());
        }
        assert!(stop.load(Ordering::Relaxed));
        assert!(!st.workspace.finish(old, Err(Error::Busy)));
        let (current, request, stop) = st.workspace.next_lookup().unwrap();
        assert_eq!(request.query, "年度成本");
        st.workspace.reset();
        assert!(stop.load(Ordering::Relaxed));
        assert!(!st.workspace.finish(current, Ok(bridge::Search { hits: vec![], more: false })));
        assert!(st.workspace.next_lookup().is_none());
        assert!(st.workspace.notice.is_none() && !st.workspace.pending);
    }

    #[test]
    fn global_file_results_merge_once_and_local_results_survive_failure() {
        use crate::search::results;
        let mut st = ready();
        st.scope = Scope::Files;
        let item = |name: &str| Hit { name: name.into(), path: format!(r"D:\Projects\{name}"), folder: false };
        st.indexed.push(item("成本.xlsm"));
        st.workspace.pending = true;
        assert!(st.workspace.finish(0, Ok(bridge::Search { hits: vec![item("成本.XLSM"), item("新成本.pdf"), item("别的.docx")], more: false })));
        assert_eq!(results(&st, "成本").len(), 2);
        st.file_kind = FileKind::Pdf;
        assert_eq!(results(&st, "成本")[0].title, "新成本.pdf");
        st.file_kind = FileKind::All;
        st.workspace.cancel();
        st.workspace.pending = true;
        assert!(st.workspace.finish(1, Err(Error::Timeout)));
        assert_eq!(results(&st, "成本").len(), 1);
        assert_eq!(results(&st, "成本")[0].title, "成本.xlsm");
    }
}
