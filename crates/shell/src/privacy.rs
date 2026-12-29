//! Boundaries of the privacy build. These are build properties, never switches
//! from a TOML file, so even a restored or malformed profile stays local.
use crate::app::Tick;
use crate::state::{Page, What};
use smooth_core::config::Config;
use smooth_core::store;
use smooth_platform::util;
use std::path::Path;

pub const ENABLED: bool = cfg!(feature = "privacy");

pub fn load() -> Config {
    let path = util::data_dir().join("config.toml");
    if !ENABLED {
        return Config::load(&path);
    }
    load_local(&path, &util::original_data_dir().join("config.toml"))
}

fn load_local(path: &Path, legacy: &Path) -> Config {
    // Don't import the old history, calendar cache or account files. Avoid
    // Config::load on the legacy file, as that can create a backup beside it.
    let first = matches!(path.try_exists(), Ok(false));
    let imported = if first { store::read_only(legacy) } else { None };
    let mut cfg = if first { imported.as_deref().map(Config::parse).unwrap_or_default() } else { Config::load(path) };
    cfg.restrict_to_local();
    if first && (imported.is_some() || matches!(legacy.try_exists(), Ok(false))) {
        // If the old file was locked or unreadable, try the import again
        // next time. In all cases the in-memory settings stay restricted.
        let _ = cfg.save(path);
    }
    cfg
}

pub fn notifications(c: &Config) -> bool {
    !ENABLED && c.reads_notifications()
}

pub fn web_url(target: &str) -> bool {
    target.trim_start().split_once(':').is_some_and(|(scheme, _)| ["https", "http", "webcal", "ftp"].iter().any(|name| scheme.eq_ignore_ascii_case(name)))
}

pub fn allow_tick(t: Tick) -> bool {
    !ENABLED || !matches!(t, Tick::Towns | Tick::Weather | Tick::Calendars | Tick::Github | Tick::Limits | Tick::Agents | Tick::Update | Tick::Clean)
}

pub fn allow_panel(p: &What) -> bool {
    if !ENABLED {
        return true;
    }
    match p {
        What::Clips | What::Code | What::Shot | What::Update | What::Weather | What::Settings(Page::Feeds | Page::Ai) => false,
        What::Widget(i) | What::Island(i) => i.local(),
        _ => true,
    }
}

#[cfg(all(feature = "privacy", test))]
mod tests {
    use super::*;
    use smooth_core::config::Island;

    #[test]
    fn old_settings_are_imported_once_without_accounts_or_history() {
        let dir = std::env::temp_dir().join(format!("smooth-privacy-{}-{}", std::process::id(), util::now()));
        let local = dir.join("Privacy");
        std::fs::create_dir_all(&local).unwrap();
        let old = dir.join("config.toml");
        let file = local.join("config.toml");
        let raw = "[search]\nproject_roots=['D:\\Projects']\n[feeds]\nclipboard=true\ngithub='testuser'\n[alerts]\nwechat_preview=true\nwechat_tray_preview=true\n";
        std::fs::write(&old, raw).unwrap();
        let c = load_local(&file, &old);
        assert!(c.alerts.wechat_preview && c.alerts.wechat && c.alerts.in_pill && !notifications(&c));
        assert!(!c.alerts.wechat_tray_preview && !c.feeds.clipboard);
        assert_eq!(c.search.project_roots, [r"D:\Projects"]);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), raw);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("testuser"));
        std::fs::remove_file(&old).unwrap();
        assert_eq!(load_local(&file, &old), c);
        std::fs::write(&file, "broken = [").unwrap();
        let safe = load_local(&file, &old);
        assert!(!safe.feeds.clipboard && !safe.general.updates && !safe.ai.codex && !notifications(&safe));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_locked_or_damaged_legacy_file_is_left_in_place_and_can_be_retried() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = std::env::temp_dir().join(format!("smooth-migrate-{}-{}", std::process::id(), util::now()));
        std::fs::create_dir(&base).unwrap();
        let old = base.join("config.toml");
        let new = base.join("Privacy/config.toml");
        std::fs::write(&old, [0xff, 0x80]).unwrap();
        assert!(!load_local(&new, &old).general.updates);
        assert!(!new.exists() && !old.with_extension("bad").exists());
        assert_eq!(std::fs::read(&old).unwrap(), [0xff, 0x80]);
        let valid: Vec<u8> = "\u{feff}[search]\nproject_roots = ['C:\\Projects']\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(&old, &valid).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&old).unwrap();
        assert!(!load_local(&new, &old).feeds.clipboard);
        drop(lock);
        assert!(!new.exists() && !old.with_extension("bad").exists());
        assert_eq!(load_local(&new, &old).search.project_roots, [r"C:\Projects"]);
        assert!(new.is_file());
        assert_eq!(std::fs::read(&old).unwrap(), valid);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn services_stay_off_but_local_search_and_pill_work() {
        assert!(web_url(" HTTPS://example.invalid/"));
        assert!(!web_url(r"C:\Projects\budget.xlsx"));
        assert!(!web_url("ms-settings:notifications"));
        assert!(!notifications(&Config::default()));
        for t in [Tick::Towns, Tick::Weather, Tick::Calendars, Tick::Github, Tick::Limits, Tick::Agents, Tick::Update, Tick::Clean] {
            assert!(!allow_tick(t));
        }
        for t in [Tick::WeChat, Tick::Pill, Tick::Files, Tick::Apps] {
            assert!(allow_tick(t));
        }
        for p in [What::Update, What::Clips, What::Weather, What::Settings(Page::Ai), What::Widget(Island::ScreenTime)] {
            assert!(!allow_panel(&p));
        }
        for p in [What::Start, What::Settings(Page::Alerts), What::Island(Island::Pill)] {
            assert!(allow_panel(&p));
        }
    }
}
