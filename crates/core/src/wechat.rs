//! WeChat for Windows may flash a window or blink its tray icon instead of sending a toast.
//! Keep flash detection separate from optional, local unread-row previews.
use crate::config::Alerts;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub fn executable(path: &str) -> bool {
    let file = path.rsplit(['\\', '/']).next().unwrap_or_default();
    file.eq_ignore_ascii_case("Weixin.exe") || file.eq_ignore_ascii_case("WeChat.exe")
}

/// Sender names are only used to prefer a native notification or honour a mute.
/// A window title or a tray tooltip is never enough to trigger the fallback.
pub fn sender(id: &str) -> bool {
    executable(id) || ["WeChat", "Weixin", "Tencent.WeChat", "Tencent.Weixin", "微信"].iter().any(|s| id.eq_ignore_ascii_case(s))
}

pub fn enabled(alerts: &Alerts, id: &str, focus: bool) -> bool {
    alerts.wechat && alerts.in_pill && !alerts.do_not_disturb && !focus && !alerts.muted.iter().any(|m| m.eq_ignore_ascii_case(id) || sender(m))
}

#[derive(Default)]
pub struct Signals {
    // Keep independent bursts for separate clients, including more than one tray icon.
    changed: HashMap<(u32, isize, u32), Instant>,
    last: HashMap<u32, Instant>,
    native: Option<Instant>,
}

const GAP: Duration = Duration::from_secs(4);
const BLINK: Duration = Duration::from_millis(1600);
/// The UI owns the deadline. A stalled window must never delay the generic alert.
pub const PREVIEW_WAIT: Duration = Duration::from_millis(500);

impl Signals {
    pub fn native(&mut self, now: Instant) {
        self.native = Some(now);
    }

    /// A single change of status must not start reading previews. Keep a delivered
    /// Windows notification ahead of the local preview even during a long blink.
    pub fn preview_due(&self, pid: u32, now: Instant) -> bool {
        self.last.get(&pid).is_some_and(|at| now.duration_since(*at) < GAP) && self.native.is_none_or(|at| now.duration_since(at) >= GAP)
    }

    /// Called on changes to a previously known icon, never on insertion or tooltip changes.
    /// Two transitions close together distinguish a blink from one change of status.
    pub fn tray(&mut self, pid: u32, hwnd: isize, uid: u32, now: Instant) -> bool {
        self.changed.retain(|_, at| now.duration_since(*at) <= BLINK);
        let key = (pid, hwnd, uid);
        if self.changed.get(&key).is_some_and(|at| now.duration_since(*at) < Duration::from_millis(80)) {
            return false;
        }
        self.changed.insert(key, now).is_some() && self.flash(pid, now)
    }

    /// A single unread message can keep flashing indefinitely. Extend the quiet period
    /// on every pulse, including ones that came from the other notification channel.
    pub fn flash(&mut self, pid: u32, now: Instant) -> bool {
        self.last.retain(|_, at| now.duration_since(*at) < GAP);
        self.last.insert(pid, now).is_none() && self.native.is_none_or(|at| now.duration_since(at) >= GAP)
    }

    pub fn foreground(&mut self, pid: u32) {
        self.last.remove(&pid);
        self.changed.retain(|(p, _, _), _| *p != pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn exact_executables_only() {
        assert!(executable(r"D:\Apps\微信\Weixin.exe"));
        assert!(executable("C:/apps/WECHAT.EXE"));
        for other in ["WeChat", "WeChat.exe.bak", "WeChatAppEx.exe", "WeixinHelper.exe", r"C:\WeChat.exe\other.exe", "微信"] {
            assert!(!executable(other));
        }
    }

    #[test]
    fn old_settings_and_notification_controls() {
        let mut a = Config::parse("[alerts]\nseconds = 10").alerts;
        assert!(!a.wechat_preview);
        assert!(!a.wechat_tray_preview);
        assert!(!Config::parse("[alerts]\nwechat_preview = true").alerts.wechat_tray_preview);
        assert!(Config::parse("[alerts]\nwechat_tray_preview = true").alerts.wechat_tray_preview);
        assert!(Config::parse("[alerts]\nwechat_preview = true").alerts.wechat_preview);
        assert!(enabled(&a, "client", false));
        assert!(!enabled(&a, "client", true));
        a.do_not_disturb = true;
        assert!(!enabled(&a, "client", false));
        a.do_not_disturb = false;
        a.muted.push("Tencent.Weixin".into());
        assert!(!enabled(&a, "client", false));
        a.muted = vec!["Client".into()];
        assert!(!enabled(&a, "client", false));
        a.muted.clear();
        a.in_pill = false;
        assert!(!enabled(&a, "client", false));
        let off = Config::parse("[alerts]\nwechat = false");
        assert!(!enabled(&off.alerts, "client", false));
    }

    #[test]
    fn blink_requires_two_changes_of_the_same_icon() {
        let mut s = Signals::default();
        let t = Instant::now();
        assert!(!s.tray(1, 20, 0, t));
        assert!(!s.tray(1, 20, 0, t + Duration::from_millis(20)));
        assert!(!s.tray(1, 20, 0, t + Duration::from_secs(3)));
        assert!(!s.tray(1, 21, 0, t + Duration::from_millis(3100)));
        assert!(!s.tray(1, 20, 1, t + Duration::from_millis(3200)));
        assert!(s.tray(1, 20, 0, t + Duration::from_millis(3500)));
        assert!(!s.flash(1, t + Duration::from_secs(4)));
    }

    #[test]
    fn continuous_blinks_merge_with_window_flashes_until_read_or_quiet() {
        let mut s = Signals::default();
        let t = Instant::now();
        assert!(s.flash(1, t));
        assert!(s.flash(2, t));
        for i in 1..45 {
            assert!(!s.tray(1, 20, 0, t + Duration::from_millis(i * 500)));
        }
        assert!(!s.flash(1, t + Duration::from_secs(23)));
        s.foreground(1);
        assert!(s.flash(1, t + Duration::from_secs(24)));
        assert!(s.flash(1, t + Duration::from_secs(29)));
    }

    #[test]
    fn previews_require_attention_and_never_preempt_native_or_read_messages() {
        let mut s = Signals::default();
        let t = Instant::now();
        assert!(!s.tray(10, 1, 0, t));
        assert!(!s.preview_due(10, t));
        assert!(s.flash(10, t));
        assert!(s.preview_due(10, t));
        assert!(!s.preview_due(11, t));
        assert!(!s.preview_due(10, t + GAP));
        s.native(t);
        assert!(!s.preview_due(10, t + Duration::from_millis(300)));
        s.foreground(10);
        assert!(!s.preview_due(10, t + GAP));
    }

    #[test]
    fn do_not_replace_a_native_message_with_a_flash() {
        let mut s = Signals::default();
        let t = Instant::now();
        s.native(t);
        assert!(!s.flash(1, t + Duration::from_millis(800)));
        assert!(s.flash(1, t + Duration::from_secs(6)));
    }
}
