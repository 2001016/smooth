//! Rank names before limiting results. The UI only sees the best matches, never the catalog.
use super::super::Hit;
use smooth_core::search::initials;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::{Component, Path, PathBuf, Prefix};

/// Type filters are applied to names in memory before either result limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    All,
    Excel,
    Word,
    Pdf,
    Image,
    Folder,
}

impl Kind {
    pub fn allows(self, hit: &Hit) -> bool {
        self.matches(&hit.name, hit.folder)
    }

    fn matches(self, name: &str, folder: bool) -> bool {
        let types: &[&str] = match self {
            Self::All => return true,
            Self::Folder => return folder,
            Self::Excel => &["xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "xltm", "csv"],
            Self::Word => &["doc", "docx", "docm", "dot", "dotx", "dotm", "rtf"],
            Self::Pdf => &["pdf"],
            Self::Image => &["jpg", "jpeg", "png", "gif", "webp", "tif", "tiff", "bmp", "svg", "ico", "heic", "heif", "avif", "jfif"],
        };
        !folder && name.rsplit_once('.').is_some_and(|(_, ext)| types.iter().any(|e| ext.eq_ignore_ascii_case(e)))
    }
}

pub(super) enum Scope {
    Global,
    Under(PathBuf),
    Project(PathBuf),
    Invalid,
}

/// Lexical checks only. Filesystem checks run on the catalog worker.
pub(super) fn project_path(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Prefix(p)) = parts.next() else { return false };
    if !matches!(p.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) || path.file_name().is_none() {
        return false;
    }
    parts.all(|part| {
        let Component::Normal(name) = part else { return false };
        let Some(s) = name.to_str() else { return false };
        !s.starts_with('.') && !s.ends_with([' ', '.']) && !s.contains([':', '\0']) && !s.eq_ignore_ascii_case("AppData")
    })
}

fn below(root: &Path, path: &Path) -> bool {
    let mut parts = path.components();
    root.components().all(|p| parts.next().is_some_and(|c| c.as_os_str().eq_ignore_ascii_case(p.as_os_str()))) && parts.clone().next().is_some() && parts.all(|p| matches!(p, Component::Normal(_)))
}

pub struct Query {
    text: String,
    terms: Vec<String>,
    pub(super) scope: Scope,
    pub(super) kind: Kind,
    required: u64,
    extension: Option<String>,
    initials: bool,
}

impl Query {
    pub fn new(input: &str) -> Self {
        let mut text = input.trim().trim_matches('"').replace('/', "\\");
        let under = text.rfind('\\').map(|at| {
            let dir = text[..=at].to_owned();
            text.drain(..=at);
            dir
        });
        let text = text.to_lowercase();
        let extension = text.rsplit_once("*.").filter(|(_, ext)| !ext.is_empty() && !ext.contains([' ', '*'])).map(|(_, ext)| ext.to_owned());
        let terms: Vec<_> = text.split(|c: char| c.is_whitespace() || c == '*').filter(|s| !s.is_empty()).map(str::to_string).collect();
        let initials = text.len() >= 3 && text.bytes().all(|b| b.is_ascii_alphanumeric()) && text.bytes().any(|b| b.is_ascii_alphabetic());
        let required = terms.iter().fold(0, |bits, s| bits | mask(s));
        let scope = under.map_or(Scope::Global, |p| Scope::Under(PathBuf::from(p)));
        Self { text, terms, scope, extension, initials, required, kind: Kind::All }
    }

    /// The selected folder is never taken from the editable search string.
    pub fn project(input: &str, root: &str, kind: Kind) -> Self {
        let mut q = Self::new(input);
        q.kind = kind;
        q.scope = if !input.contains(['/', '\\', ':', '\0']) && project_path(Path::new(root)) { Scope::Project(PathBuf::from(root)) } else { Scope::Invalid };
        q
    }

    pub fn empty(&self) -> bool {
        matches!(self.scope, Scope::Invalid) || self.terms.is_empty() && matches!(self.scope, Scope::Global)
    }

    fn rank(&self, name: &str, py: &str, folder: bool) -> Option<i32> {
        if self.empty() || !self.kind.matches(name, folder) {
            return None;
        }
        if self.terms.is_empty() && matches!(self.scope, Scope::Project(_)) {
            return Some(100); // No name preference: show most recently changed first.
        }
        if let Some(ext) = &self.extension {
            if folder || !name.rsplit_once('.').is_some_and(|(_, e)| e == ext) {
                return None;
            }
        }
        let exact = name == self.text;
        let stem = !folder && name.rsplit_once('.').is_some_and(|(s, _)| s == self.text);
        let base = if exact {
            if folder {
                975
            } else {
                1040
            }
        } else if stem {
            930
        } else if self.terms.iter().all(|part| name.contains(part)) {
            if name.starts_with(&self.text) {
                680
            } else if self.terms.len() > 1 {
                570
            } else {
                495
            }
        } else if self.initials && py.contains(&self.text) {
            if py.starts_with(&self.text) {
                410
            } else {
                315
            }
        } else {
            return None;
        };
        let penalty = if exact || self.extension.is_some() { 0 } else { name.len().saturating_sub(self.text.len()).min(90) as i32 };
        Some(base - penalty)
    }

    /// Use the same scores when merging a short list with apps and project folders.
    pub fn score(&self, hit: &Hit) -> Option<i32> {
        if let Scope::Project(root) = &self.scope {
            if !below(root, Path::new(&hit.path)) {
                return None;
            }
        }
        let py = if self.initials && !hit.name.is_ascii() { initials(&hit.name) } else { String::new() };
        self.rank(&hit.name.to_lowercase(), &py, hit.folder)
    }
}

// A compact directory page. Child entries point at other pages. Each folder
// name occurs once, even when thousands of files share a long path prefix.
const FILE: u32 = u32::MAX;
#[derive(Default, PartialEq, Eq)]
pub(super) struct Page {
    pub directory_id: u64,
    text: String,
    rows: Vec<Row>,
    mask: u64,
}

#[derive(PartialEq, Eq)]
struct Row {
    at: u32,
    modified: u32,
    child: u32,
    original: u16,
    folded: u16,
    initials: u16,
}

// A cheap negative test only. Folded names and initials both contribute so
// a page can never be skipped merely because the match was transliterated.
fn mask(text: &str) -> u64 {
    text.bytes().fold(0, |bits, c| bits | 1u64 << (c & 63))
}

impl Page {
    pub fn push(&mut self, name: &str, folder: bool, modified: u64) {
        // Seconds since 1970 fit in four bytes. Used only to break score ties.
        let modified = (modified / 10_000_000).saturating_sub(11_644_473_600).min(u32::MAX as u64) as u32;
        self.add(name, folder, modified);
    }

    fn add(&mut self, name: &str, folder: bool, modified: u32) {
        let at = self.text.len() as u32;
        self.text.push_str(name);
        let start = self.text.len();
        if name.is_ascii() {
            if name.as_bytes().iter().any(u8::is_ascii_uppercase) {
                self.text.push_str(name);
                self.text[start..].make_ascii_lowercase();
            }
        } else if name.chars().any(char::is_uppercase) {
            self.text.push_str(&name.to_lowercase());
        }
        let folded = self.text.len() - start;
        self.mask |= mask(if folded == 0 { name } else { &self.text[start..] });
        let py = if name.is_ascii() { String::new() } else { initials(name) };
        self.text.push_str(&py);
        self.mask |= mask(&py);
        self.rows.push(Row { at, original: name.len() as u16, folded: folded as u16, initials: py.len() as u16, child: if folder { 0 } else { FILE }, modified });
    }

    // Only original names, directory IDs, file/folder flags and tie-break dates
    // persist. All search keys and indices are derived again in memory.
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.extend(self.directory_id.to_le_bytes());
        out.extend((self.rows.len() as u32).to_le_bytes());
        for row in &self.rows {
            let len = row.original | if row.child == FILE { 0 } else { 0x8000 };
            out.extend(len.to_le_bytes());
            out.extend(row.modified.to_le_bytes());
            out.extend_from_slice(self.parts(row).0.as_bytes());
        }
    }

    pub(super) fn decode(input: &mut &[u8]) -> Option<Self> {
        let directory_id = u64::from_le_bytes(input.split_off(..8)?.try_into().ok()?);
        let count = u32::from_le_bytes(input.split_off(..4)?.try_into().ok()?) as usize;
        if count > input.len() / 7 || count > 4_000_000 {
            return None;
        }
        let mut page = Self { directory_id, rows: Vec::with_capacity(count), text: String::with_capacity((count * 28).min(input.len())), mask: 0 };
        for _ in 0..count {
            let len = u16::from_le_bytes(input.split_off(..2)?.try_into().ok()?);
            let folder = len & 0x8000 != 0;
            let modified = u32::from_le_bytes(input.split_off(..4)?.try_into().ok()?);
            let name = std::str::from_utf8(input.split_off(..(len & 0x7fff) as usize)?).ok()?;
            if name.is_empty()
                || name.len() > 1024
                || matches!(name, "." | "..")
                || name.as_bytes().iter().any(|b| matches!(b, b'/' | b'\\' | b':' | 0))
                || folder && (name.starts_with('.') || name.eq_ignore_ascii_case("AppData"))
            {
                return None;
            }
            page.add(name, folder, modified);
        }
        page.finish();
        Some(page)
    }

    fn parts(&self, row: &Row) -> (&str, &str, &str) {
        let (original, rest) = self.text[row.at as usize..].split_at(row.original as usize);
        let (folded, rest) = rest.split_at(row.folded as usize);
        (original, if folded.is_empty() { original } else { folded }, &rest[..row.initials as usize])
    }

    pub fn name(&self, slot: usize) -> &str {
        self.parts(&self.rows[slot]).0
    }

    pub fn folders(&self) -> impl Iterator<Item = (&str, usize)> {
        self.rows.iter().filter(|r| r.child != FILE).map(|r| (self.parts(r).0, r.child as usize))
    }

    pub fn link(&mut self, mut add: impl FnMut(usize, &str) -> usize) {
        for (slot, row) in self.rows.iter_mut().enumerate() {
            if row.child != FILE {
                let start = row.at as usize;
                row.child = add(slot, &self.text[start..start + row.original as usize]) as u32;
            }
        }
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn finish(&mut self) {
        self.rows.shrink_to_fit();
        self.text.shrink_to_fit();
    }
}

// Limit each kind independently. A full page of directories can't crowd out a
// file in the Files filter or a late exact match from another drive.
type Candidate<'a> = (i32, u32, &'a str, usize);
#[derive(Default)]
pub(super) struct Best<'a> {
    files: BinaryHeap<Reverse<Candidate<'a>>>,
    folders: BinaryHeap<Reverse<Candidate<'a>>>,
}

impl<'a> Best<'a> {
    pub fn add(&mut self, q: &Query, dir: usize, page: &'a Page) {
        if page.mask & q.required != q.required {
            return;
        }
        for row in &page.rows {
            let (original, name, py) = page.parts(row);
            let folder = row.child != FILE;
            let Some(score) = q.rank(name, py, folder) else { continue };
            let (heap, limit) = if folder { (&mut self.folders, 96) } else { (&mut self.files, 160) };
            let candidate = (score, row.modified, original, dir);
            if heap.len() < limit {
                heap.push(Reverse(candidate));
            } else if let Some(mut bottom) = heap.peek_mut() {
                if candidate > bottom.0 {
                    *bottom = Reverse(candidate);
                }
            }
        }
    }

    pub fn finish(self, path: impl Fn(usize) -> PathBuf) -> Vec<Hit> {
        let mut out = Vec::with_capacity(self.files.len() + self.folders.len());
        for (heap, folder) in [(self.files, false), (self.folders, true)] {
            for Reverse((_, _, name, dir)) in heap.into_sorted_vec() {
                out.push(Hit { name: name.into(), path: path(dir).join(name).to_string_lossy().into_owned(), folder });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_filter_runs_before_limit_and_accepts_empty_input() {
        let mut page = Page::default();
        for i in 0..220 {
            page.push(&format!("成本{i}.txt"), false, i);
        }
        for name in ["目标成本模型.XLSM", "目标成本模型.docX", "目标成本模型.pdf", "目标成本模型.PnG", "目标成本模型.pdf.bak"] {
            page.push(name, false, 0);
        }
        page.push("成本.xlsx", true, 0);
        let root = r"D:\年度 项目";
        for (kind, name) in [(Kind::Excel, "目标成本模型.XLSM"), (Kind::Word, "目标成本模型.docX"), (Kind::Pdf, "目标成本模型.pdf"), (Kind::Image, "目标成本模型.PnG"), (Kind::Folder, "成本.xlsx")]
        {
            for text in ["", "成本", "本 成"] {
                let query = Query::project(text, root, kind);
                let mut best = Best::default();
                best.add(&query, 0, &page);
                let hits = best.finish(|_| PathBuf::from(root));
                assert_eq!(hits.len(), 1, "{kind:?} {text}");
                assert_eq!(hits[0].name, name);
                assert!(kind.allows(&hits[0]));
                assert!(query.score(&hits[0]).is_some());
            }
        }
    }

    #[test]
    fn project_never_reinterprets_input_as_a_root() {
        let root = r"D:\项目";
        let hit = |dir: &str| Hit { name: "成本汇总.XLSX".into(), path: format!(r"{dir}\成本汇总.XLSX"), folder: false };
        for text in ["CBHZ", "汇 成本", "*.xlsx", "成本", ""] {
            let query = Query::project(text, root, Kind::Excel);
            assert!(query.score(&hit(r"d:\项目\部室")).is_some());
            for other in [r"D:\项目副本", r"D:\项目\..\其他", r"D:\其他", r"E:\项目", r"\\server\项目"] {
                assert_eq!(query.score(&hit(other)), None, "{other}");
            }
        }
        for dir in ["", r"C:\", "D:项目", r"..\项目", r"D:\项目\..\其他", r"\\server\share", r"\\?\D:\项目", r"D:\.private", r"D:\AppData\cache", r"D:\项目."] {
            assert!(Query::project("", dir, Kind::All).empty(), "{dir}");
        }
        for text in [r"..\成本", r"D:\其他\成本", "//share/成本", "C:成本"] {
            assert!(Query::project(text, root, Kind::All).empty(), "{text}");
        }
    }

    #[test]
    fn search_by_name_stem_initials_words_extension_or_local_path() {
        let mut page = Page::default();
        page.push("青岩随记7K9.TXT", false, 1);
        page.push("青岩随记7K9.txt.bak", false, 2);
        page.push("青岩随记7K9.txt", true, 3);
        let hits = |text| {
            let mut best = Best::default();
            best.add(&Query::new(text), 0, &page);
            best.finish(|_| PathBuf::from(r"D:\Reports\Archive"))
        };
        for q in ["青岩随记7k9.txt", "青岩随记7K9", "岩随", "记", "随记 青岩", "QYSJ", "7K9 *.txt", "d:/reports/岩随", r#""D:\Reports\Archive\青岩随记7k9.TXT""#] {
            let found = hits(q);
            assert_eq!(found.first().map(|h| h.name.as_str()), Some("青岩随记7K9.TXT"), "{q}");
            assert!(Query::new(q).score(&found[0]).is_some());
        }
        assert_eq!(hits("*.txt").len(), 1);
        for q in ["", "*", "  ", "未命中", "*.doc"] {
            assert!(hits(q).is_empty(), "{q}");
        }
    }

    #[test]
    fn rank_all_drives_before_limiting_and_keep_folders_separate() {
        let mut a = Page::default();
        for i in 0..450 {
            a.push(&format!("预算表修订稿{i}.txt"), false, i);
            a.push(&format!("预算表目录{i}"), true, i);
        }
        let mut b = Page::default();
        b.push("预算表.txt", false, 0);
        let mut best = Best::default();
        let q = Query::new("预算表");
        best.add(&q, 0, &a);
        best.add(&q, 1, &b);
        let found = best.finish(|id| PathBuf::from([r"C:\A", r"D:\B"][id]));
        assert_eq!(found[0].path, r"D:\B\预算表.txt");
        assert_eq!(found.iter().filter(|x| x.folder).count(), 96);
        assert_eq!(found.iter().filter(|x| !x.folder).count(), 160);
    }
}
