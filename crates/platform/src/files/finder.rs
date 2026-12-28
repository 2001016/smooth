//! The dedicated search window. Keep native Everything expressions intact and
//! apply category and order in the index before limiting the results.
use super::{elsewhere, everything, search, Hit};
use smooth_core::search::{han_initial, score};
use std::cmp::Reverse;
use std::path::Path;

const EXTENSIONS: [&str; 4] = ["xls;xlsx;xlsm;xlsb;xlt;xltx;xltm;csv", "doc;docx;docm;dot;dotx;dotm;rtf", "pdf", "jpg;jpeg;jpe;png;gif;webp;bmp;tif;tiff;ico;avif;heic;heif;svg"];
const SORT_NAME: u32 = 1;
const SORT_SIZE: u32 = 6;
const SORT_RECENT: u32 = 14;

fn category_filter(query: &str, category: usize) -> String {
    match category {
        1 => format!("file: <{query}>"),
        2 => format!("folder: <{query}>"),
        3..=6 => format!("file: ext:{} <{query}>", EXTENSIONS[category - 3]),
        _ => query.to_string(),
    }
}

fn accepts(hit: &Hit, category: usize) -> bool {
    match category {
        1 => !hit.folder,
        2 => hit.folder,
        3..=6 => {
            let ext = Path::new(&hit.name).extension().and_then(|e| e.to_str()).unwrap_or_default();
            !hit.folder && EXTENSIONS[category - 3].split(';').any(|e| e.eq_ignore_ascii_case(ext))
        }
        _ => true,
    }
}

// Only build a regex from a short, plain abbreviation. A second cheap regex
// rejects non-Han names before PCRE needs to examine the larger classes.
fn initials(query: &str) -> Option<String> {
    if !(2..=12).contains(&query.len()) || !query.bytes().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut pattern = String::new();
    for letter in query.bytes() {
        let chars = han_initial(letter);
        if chars.is_empty() {
            return None;
        }
        pattern.push('[');
        pattern.push_str(chars);
        pattern.push(']');
    }
    Some(format!(r#"nopath:regex:"[㐀-鿿]{{{}}}" nopath:regex:"{pattern}""#, query.len()))
}

fn rank(query: &str, hits: &mut [Hit]) {
    // Keep original index order for ties, including native syntax like ext:pdf.
    if !query.contains(['<', '>', '!', '|', ':', '"', '\\', '/', '?', '*']) {
        hits.sort_by_cached_key(|h| Reverse(score(query, &h.name).unwrap_or_default()));
    }
}

fn windows(query: &str, category: usize, sort: usize, limit: usize) -> Vec<Hit> {
    let sample = (limit * 4).min(1000);
    let mut hits = search(query, sample).unwrap_or_default();
    hits.extend(elsewhere(query, sample));
    hits.retain(|h| accepts(h, category));
    match sort {
        1 => hits.sort_by_cached_key(|h| Reverse(std::fs::metadata(&h.path).and_then(|m| m.modified()).ok())),
        2 => hits.sort_by_cached_key(|h| Reverse(std::fs::metadata(&h.path).ok().map(|m| m.len()))),
        3 => hits.sort_by_cached_key(|h| h.name.to_lowercase()),
        _ => rank(query, &mut hits),
    }
    hits.truncate(limit);
    hits
}

/// Run on a WinRT worker. Categories: all, files, folders, Excel, Word, PDF,
/// images. Sort: relevance, newest first, largest first, alphabetical.
pub fn super_search(query: &str, category: usize, sort: usize, limit: usize) -> (String, Vec<Hit>) {
    let q = query.trim();
    let limit = limit.min(500);
    if q.is_empty() || q.contains('\0') || limit == 0 {
        return (String::new(), vec![]);
    }
    let order = match sort {
        2 => SORT_SIZE,
        3 => SORT_NAME,
        _ => SORT_RECENT,
    };
    let py = initials(q);
    let expression = match (&py, sort) {
        (Some(p), 1..=3) => format!("<{q}> | <{p}>"),
        _ => q.to_string(),
    };
    let sample = if sort == 0 { (limit * 3).min(750) } else { limit };
    let Some(mut hits) = everything::raw(&category_filter(&expression, category), sample, order, 1800) else {
        return ("Windows Search".into(), windows(q, category, sort, limit));
    };
    if sort == 0 {
        // Common Latin fragments can fill a whole page. Give Han matches
        // their own candidate pool before comparing relevance.
        if let Some(pattern) = py {
            if let Some(extra) = everything::raw(&category_filter(&pattern, category), sample, order, 1800) {
                hits.extend(extra);
            }
        }
        rank(q, &mut hits);
    }
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| accepts(h, category) && seen.insert(h.path.clone()));
    hits.truncate(limit);
    ("Everything".into(), hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(name: &str, folder: bool) -> Hit {
        Hit { name: name.into(), path: format!(r"C:\{name}"), folder }
    }

    #[test]
    fn expressions_are_grouped_and_not_reinterpreted_as_initials() {
        let expr = r#""C:\Work files\" <*.xls* | *.csv> size:>1mb"#;
        assert_eq!(category_filter(expr, 0), expr);
        assert_eq!(category_filter(expr, 2), format!("folder: <{expr}>"));
        for q in [expr, "ext:pdf", "a*", "s|s", "the data", "   ", "m", "中文", "longlonglonglong"] {
            assert!(initials(q).is_none(), "{q}");
        }
    }

    #[test]
    fn file_types_and_folders_stay_distinct() {
        assert!(accepts(&hit("表格.XLSM", false), 3));
        assert!(accepts(&hit("报告.DocX", false), 4));
        assert!(accepts(&hit("图片.webp", false), 6));
        assert!(!accepts(&hit("图片.webp", true), 6));
        assert!(!accepts(&hit("报告.pdf.exe", false), 5));
        assert!(accepts(&hit("报告.pdf", true), 2));
    }

    #[test]
    fn abbreviated_and_polyphonic_names_are_candidates() {
        for (query, name) in [("tkcbcs", "铜矿成本测算"), ("CQ", "重庆"), ("zq", "重庆")] {
            assert!(initials(query).is_some());
            for (c, ch) in query.bytes().zip(name.chars()) {
                assert!(han_initial(c).contains(ch));
            }
        }
        let mut hits = [hit("junkfiletkcbcsbackup", false), hit("铜矿成本测算.xlsx", false)];
        rank("tkcbcs", &mut hits);
        assert_eq!(hits[0].name, "铜矿成本测算.xlsx");
    }

    #[test]
    #[ignore = "requires a running Everything instance indexing the Cargo target directory"]
    fn ipc_matches_a_local_synthetic_workbook_by_initials() {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        let file = dir.join(format!("smooth-finder-{}-铜矿成本测算.xlsx", std::process::id()));
        std::fs::File::create_new(&file).unwrap();
        let scope = format!(r#"parent:"{}" smooth-finder-{}-"#, dir.display(), std::process::id());
        let pattern = initials("tkcbcs").unwrap();
        let filter = category_filter(&format!("{scope} {pattern}"), 3);
        let mut hits = vec![];
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            hits = everything::raw(&filter, 10, SORT_RECENT, 1800).unwrap_or_default();
            if !hits.is_empty() {
                break;
            }
        }
        std::fs::remove_file(&file).unwrap();
        assert!(hits.iter().any(|h| Path::new(&h.path) == file));
    }
}
