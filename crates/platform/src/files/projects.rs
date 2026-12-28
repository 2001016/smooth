//! Folder names only. No persisted catalog and no per-keystroke directory enumeration.
use super::Hit;
use std::collections::{HashSet, VecDeque};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct Project {
    pub hit: Hit,
    name: String,
    undated: String,
    initials: String,
}

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '.' | '—' | '–' | '－' | '·')).flat_map(char::to_lowercase).collect()
}

/// Recognise a year followed by a month and an optional day. Keep other project numbers.
fn undated(s: &str) -> &str {
    let sep = |c: char| c.is_whitespace() || "-_.—–－年月日/".contains(c);
    let s = s.trim_start();
    let Some(_) = s.get(..4).and_then(|v| v.parse::<u16>().ok()).filter(|y| (1900..=2199).contains(y)) else { return s };
    let rest = &s[4..];
    let mut tail = rest.trim_start_matches(sep);
    let packed = tail.len() == rest.len();
    for max in [12, 31] {
        let n = tail.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 && max == 31 {
            break;
        }
        let n = if packed { 2 } else { n };
        if !(1..=2).contains(&n) || !tail.get(..n).and_then(|p| p.parse::<u8>().ok()).is_some_and(|x| x > 0 && x <= max) {
            return if max == 31 && !packed { tail } else { s };
        }
        tail = tail[n..].trim_start_matches(sep);
    }
    if tail.is_empty() {
        s
    } else {
        tail
    }
}

impl Project {
    pub fn new(name: String, path: String) -> Self {
        let bare = compact(undated(&name));
        let initials = smooth_core::search::initials(&bare);
        Self { name: compact(&name), undated: bare, initials, hit: Hit { name, path, folder: true } }
    }
    fn rank(&self, q: &str) -> Option<i32> {
        let base = if self.name == q {
            1250
        } else if self.undated == q {
            1200
        } else if self.undated.starts_with(q) {
            890
        } else if self.name.contains(q) {
            710
        } else if q.len() >= 3 && q.bytes().all(|c| c.is_ascii_alphabetic()) && self.initials.contains(q) {
            if self.initials == q {
                860
            } else {
                430
            }
        } else {
            return None;
        };
        Some(base - self.undated.chars().count().min(90) as i32)
    }
}

pub fn matching<'a>(items: &'a [Project], query: &str) -> Vec<(&'a Hit, i32)> {
    let q = compact(query);
    if q.is_empty() {
        return vec![];
    }
    let mut hits: Vec<_> = items.iter().filter_map(|p| Some((&p.hit, p.rank(&q)?))).collect();
    hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.name.cmp(&a.0.name)).then_with(|| a.0.path.cmp(&b.0.path)));
    hits.truncate(80);
    hits
}

// Exclude hidden/system directories, links, offline files, and recall-on-access placeholders.
fn ordinary(m: &std::fs::Metadata) -> bool {
    m.is_dir() && m.file_attributes() & (0x2 | 0x4 | 0x400 | 0x1000 | 0x40000 | 0x400000) == 0
}
pub fn collect(roots: &[String]) -> Vec<Project> {
    let disks = crate::stats::fixed();
    let mut todo = VecDeque::new();
    let mut seen = HashSet::new();
    for root in roots {
        let path = Path::new(root);
        let mut parts = path.components();
        let Some(Component::Prefix(p)) = parts.next() else { continue };
        let std::path::Prefix::Disk(drive) = p.kind() else { continue };
        if !disks.contains(&(drive as char).to_ascii_uppercase()) || parts.next() != Some(Component::RootDir) {
            continue;
        }
        let mut dir = PathBuf::from(format!("{}:\\", drive as char));
        if parts.all(|c| {
            if let Component::Normal(name) = c {
                dir.push(name);
                std::fs::symlink_metadata(&dir).is_ok_and(|m| ordinary(&m))
            } else {
                false
            }
        }) && dir.parent().is_some()
        {
            todo.push_back((dir, 0));
        }
    }
    let mut out = vec![];
    while let Some((dir, depth)) = todo.pop_front() {
        if !seen.insert(dir.to_string_lossy().to_lowercase()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            if !entry.metadata().is_ok_and(|m| ordinary(&m)) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "__pycache__" | "vendor") {
                continue;
            }
            let path = entry.path();
            out.push(Project::new(name, path.to_string_lossy().into_owned()));
            if out.len() >= 30000 {
                return out;
            }
            if depth < 11 {
                todo.push_back((path, depth + 1));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn date_separator_and_folder_ranking() {
        for title in ["2026-12-5 青云山铜矿项目", "2025-8-青云山铜矿项目", "2026年12月5日青云山铜矿项目", "20261205_青云山铜矿项目"] {
            assert_eq!(undated(title), "青云山铜矿项目");
        }
        assert_eq!(undated("2026-99 资料"), "2026-99 资料");
        let rows: Vec<_> = ["关于青云山铜矿项目的资料", "2026-12-5 青云山铜矿项目", "2025-8-青云山铜矿项目"].into_iter().map(|s| Project::new(s.into(), s.into())).collect();
        assert_eq!(matching(&rows, "青云山 铜矿项目")[0].0.name, "2026-12-5 青云山铜矿项目");
        assert_eq!(matching(&rows, "云山铜矿").len(), 3);
        assert_eq!(matching(&rows, "qystkxm").len(), 3);
        assert_eq!(matching(&rows, "2026-12").len(), 1);
        assert!(matching(&rows, " - ").is_empty());
    }
}
