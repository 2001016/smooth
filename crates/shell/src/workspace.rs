//! Voluntary bookmarks, scoped groups and one-shot calls to user-selected local tools.
use crate::state::{FileKind, State};
use smooth_core::config::{LocalTool, SearchCfg};
use smooth_core::i18n::tr;
use smooth_platform::{
    bridge::{self, Error, Tool},
    files::{local::Query, Hit},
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

#[derive(Default)]
pub struct Workspace {
    pub group: Group,
    pub parents: Vec<Group>,
    pub generation: u64,
    pub pending: bool,
    pub notice: Option<&'static str>,
    extra: Vec<Hit>,
}
impl Workspace {
    pub fn cancel(&mut self) {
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
                self.notice = Some(explain(e));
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
}
