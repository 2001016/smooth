//! Optional preview of Weixin's own tray reminder. The client provides a
//! badged avatar and name here, not a message snippet. Never use a cached
//! (hidden) popup, the main window's pixels, or the desktop as a substitute.
use super::{main_title, row::distance, strip, Card, Source};
use crate::{image::Pixels, tray, util, wins};
use smooth_core::wechat::PREVIEW_WAIT;
use std::sync::Weak;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

fn class(h: HWND) -> String {
    let mut buf = [0; 96];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn is_qt(name: &str, suffix: &str) -> bool {
    name.strip_prefix("Qt").and_then(|s| s.strip_suffix(suffix)).is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
}

impl Source {
    pub fn tray_icon(icon: &tray::Icon, pid: u32) -> Option<Self> {
        let source = Self { pid, hwnd: icon.hwnd };
        (icon.pin_key == "app:weixin:0" && icon.uid == 0 && icon.available() && source.is_tray()).then_some(source)
    }

    pub fn is_tray(self) -> bool {
        let h = util::hwnd(self.hwnd);
        self.pid != 0 && wins::pid(h) == self.pid && is_qt(&class(h), "WxTrayIconMessageWindowClass")
    }
}

fn background(pid: u32) -> bool {
    client(pid, true).is_some()
}

// Require exactly one normal client. Ignore the tray callback, login and tool windows.
pub(super) fn client(pid: u32, hidden_only: bool) -> Option<Source> {
    unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let (pid, handles) = unsafe { &mut *(l.0 as *mut (u32, Vec<HWND>)) };
        if wins::pid(h) == *pid {
            handles.push(h);
        }
        true.into()
    }
    let mut found = (pid, Vec::<HWND>::new());
    unsafe { EnumWindows(Some(collect), LPARAM(&mut found as *mut _ as isize)) }.ok()?;
    let mut main = None;
    for h in found.1 {
        if !is_qt(&class(h), "QWindowIcon") || !main_title(&wins::title(util::id(h))) {
            continue;
        }
        let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            if GetWindowPlacement(h, &mut wp).is_err() || (hidden_only && IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool()) {
                return None;
            }
        }
        let r = wp.rcNormalPosition;
        if r.right - r.left >= 540 && r.bottom - r.top >= 340 {
            if main.is_some() {
                return None;
            }
            main = Some(Source { pid, hwnd: util::id(h) });
        }
    }
    main
}

fn visible_popup(pid: u32) -> Option<HWND> {
    unsafe extern "system" fn find(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let (pid, found) = unsafe { &mut *(l.0 as *mut (u32, Option<HWND>)) };
        if wins::pid(h) == *pid && unsafe { IsWindowVisible(h).as_bool() } && is_qt(&class(h), "QWindowToolSaveBits") {
            *found = Some(h);
            return false.into();
        }
        true.into()
    }
    let mut found = (pid, None::<HWND>);
    let _ = unsafe { EnumWindows(Some(find), LPARAM(&mut found as *mut _ as isize)) };
    found.1
}

fn unit(n: u32, dpi: u32) -> u32 {
    (n * dpi + 48) / 96
}

fn single_row(w: i32, h: i32, dpi: u32) -> bool {
    (96..=384).contains(&dpi) && w.abs_diff(unit(290, dpi) as i32) <= 1 && h.abs_diff(unit(152, dpi) as i32) <= 1
}

fn read(h: HWND, pid: u32, dark: bool) -> Option<Card> {
    let mut rect = RECT::default();
    let dpi = unsafe { GetDpiForWindow(h) };
    unsafe {
        let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let required = (WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST).0;
        if style & required != required || wins::pid(h) != pid || !IsWindowVisible(h).as_bool() || GetClientRect(h, &mut rect).is_err() || !single_row(rect.right, rect.bottom, dpi) {
            return None;
        }
    }
    // Exclude the footer actions even from the temporary bitmap.
    let pixels = strip(h, unit(256, dpi) as i32, unit(80, dpi) as i32)?;
    if wins::pid(h) != pid || !unsafe { IsWindowVisible(h).as_bool() } {
        return None;
    }
    card(&pixels, dpi, dark)
}

/// Only request a new popup for this one burst. Release its anchor as soon
/// as the row is ready. No repaint or restore operation on the main window.
pub(super) fn request(source: Source, icon: &tray::Icon, when: Instant, live: Weak<()>, dark: bool) -> Option<Card> {
    let pid = source.pid;
    let until = when + PREVIEW_WAIT - Duration::from_millis(30);
    let valid = || Instant::now() < until && live.strong_count() != 0 && wins::pid(util::hwnd(wins::foreground())) != pid && source.is_tray();
    if !valid() || source.hwnd != icon.hwnd || !util::process_path(pid).is_some_and(|p| smooth_core::wechat::executable(&p)) || !background(pid) || visible_popup(pid).is_some() {
        return None;
    }
    let hover = tray::unread_popup(icon, pid, until)?;
    while valid() {
        std::thread::sleep(Duration::from_millis(16));
        let Some(h) = visible_popup(pid) else { continue };
        // Let Qt finish replacing the contents of a reused popup.
        std::thread::sleep(Duration::from_millis(42));
        if !valid() || visible_popup(pid) != Some(h) {
            break;
        }
        if let Some(card) = read(h, pid, dark) {
            drop(hover);
            return (valid() && background(pid)).then_some(card);
        }
    }
    None
}

// Layout in 96-dpi units for a single unread conversation. Keep the original
// red count (including 99+) and glyphs, without interpreting them as text.
fn card(p: &Pixels, dpi: u32, dark: bool) -> Option<Card> {
    if !(96..=384).contains(&dpi) || p.w != unit(256, dpi) || p.h != unit(80, dpi) || p.bgra.len() != (p.w * p.h * 4) as usize {
        return None;
    }
    let u = |x| unit(x, dpi);
    let pixel = |x, y| {
        let idx = ((y * p.w + x) * 4u32) as usize;
        &p.bgra[idx..idx + 4]
    };
    let at = |x, y| pixel(u(x), u(y));
    let bg = at(33, 50);
    if (37..73).any(|y| distance(at(33, y), bg) > 5) || (86..250).any(|x| distance(at(x, 36), bg) > 5) {
        return None;
    }
    let (mut red, mut digit) = (0, 0);
    for y in 33..48 {
        for x in 65..81 {
            let c = at(x, y);
            if c[2] > 220 && c[0].abs_diff(c[1]) < 27 && (40..=113).contains(&c[1]) {
                red += 1;
            }
            if (69..77).contains(&x) && (36..45).contains(&y) && c[2] > 215 && c[0].min(c[1]) > 145 {
                digit += 1;
            }
        }
    }
    if red < 75 || digit < 2 {
        return None;
    }
    let (mut end, mut ink, mut peak) = (0, 0, 0);
    for y in 40..71 {
        for x in 85..255 {
            let d = distance(at(x, y), bg);
            if d > 24 {
                end = end.max(x);
                peak = peak.max(d);
                ink += 1;
            }
        }
    }
    if peak < 32 || ink < 4 {
        return None;
    }
    let mut face = Pixels { w: u(46), h: u(46), bgra: Vec::with_capacity((u(46) * u(46) * 4) as usize) };
    for y in u(31)..u(31) + face.h {
        for x in u(36)..u(36) + face.w {
            let c = pixel(x, y);
            let edge = x < u(40) || x >= u(70) || y < u(40) || y >= u(70);
            if edge && distance(c, bg) <= 5 {
                face.bgra.extend_from_slice(&[0; 4]);
            } else {
                face.bgra.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    }
    let w = u((end + 4).min(256)) - u(84);
    let mut lines = Pixels { w, h: u(41), bgra: vec![0; (w * u(41) * 4) as usize] };
    for y in 0..lines.h {
        for x in 0..w {
            let d = distance(pixel(u(84) + x, u(35) + y), bg);
            if d > 5 {
                let a = (d.min(peak) as u32 * 255 / peak as u32) as u8;
                let tone = if dark { a } else { a / 12 };
                let k = ((y * w + x) * 4) as usize;
                lines.bgra[k..k + 4].copy_from_slice(&[tone, tone, tone, a]);
            }
        }
    }
    Some(Card { face, lines, tray: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Generated geometry only. No client images or message text in test data.
    fn sample(dpi: u32, digit: bool, name: bool, night: bool) -> Pixels {
        let u = |v| unit(v, dpi);
        let (w, h) = (u(256), u(80));
        let mut p = Pixels { w, h, bgra: Vec::with_capacity((w * h * 4) as usize) };
        for y in 0..h {
            for x in 0..w {
                let inside = |a, b, c, d| (u(a)..u(c)).contains(&x) && (u(b)..u(d)).contains(&y);
                let colour = if digit && inside(72, 36, 75, 45) {
                    [253, 253, 253, 255]
                } else if inside(65, 33, 81, 48) {
                    [65, 66, 250, 255]
                } else if inside(37, 37, 73, 73) {
                    [170, 80, 25, 255]
                } else if name && inside(86, 48, 126, 62) {
                    if night {
                        [220; 4]
                    } else {
                        [35; 4]
                    }
                } else if night {
                    [27; 4]
                } else {
                    [232; 4]
                };
                p.bgra.extend_from_slice(&colour);
            }
        }
        p
    }

    #[test]
    fn keep_the_actual_badge_and_name_at_display_scale() {
        for dpi in [96, 120, 144, 168, 192, 384] {
            for dark in [true, false] {
                let p = sample(dpi, true, true, !dark);
                let c = card(&p, dpi, dark).unwrap();
                assert!(c.tray);
                assert_eq!(c.face.w, unit(46, dpi));
                assert_eq!(c.face.bgra.len(), (c.face.w * c.face.h * 4) as usize);
                let face = c.face.bgra.as_chunks::<4>().0;
                assert!(face.contains(&[65, 66, 250, 255]));
                assert!(face.contains(&[253, 253, 253, 255]));
                assert!(c.lines.bgra.as_chunks::<4>().0.iter().any(|px| px[3] == 255 && (px[0] > 127) == dark));
            }
        }
    }

    #[test]
    fn reject_missing_digits_name_and_short_buffers() {
        for p in [sample(96, false, true, true), sample(96, true, false, false)] {
            assert!(card(&p, 96, false).is_none());
        }
        let mut p = sample(96, true, true, false);
        assert!(card(&p, 120, false).is_none());
        p.bgra.fill(0);
        assert!(card(&p, 96, false).is_none());
        p.bgra.truncate(1400);
        assert!(card(&p, 96, true).is_none());
    }

    #[test]
    fn exclude_multi_chat_popups_and_other_windows() {
        assert!(is_qt("Qt51514QWindowToolSaveBits", "QWindowToolSaveBits"));
        assert!(!is_qt("Qt51514QWindowIcon", "QWindowToolSaveBits"));
        assert!(!is_qt("QtQWindowToolSaveBits", "QWindowToolSaveBits"));
        assert!(!is_qt("NotQt51514QWindowToolSaveBits", "QWindowToolSaveBits"));
        assert!(single_row(290, 152, 96));
        assert!(single_row(363, 190, 120));
        assert!(!single_row(290, 204, 96));
        assert!(!single_row(290, 152, 192));
        assert!(!single_row(290, 152, 0));
    }
}
