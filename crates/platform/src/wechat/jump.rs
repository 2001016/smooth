//! A user click may follow a reordered chat list. Re-identify one unread
//! conversation from the preview, never replay a stored position.
use super::{unread, Card, List, Source};
use crate::{image::Pixels, util, wins};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone)]
pub struct Target {
    origin: Source,
    tray: bool,
    identity: Arc<Identity>,
}

struct Identity {
    // Only the inside of the avatar and the first line's ink. Neither a
    // badge count nor a message snippet is part of the sender's identity.
    face: Vec<[u8; 3]>,
    ink: Vec<u8>,
    aspect: f32,
}

const SIDE: usize = 24;
const COLS: usize = 48;
const ROWS: usize = 16;

fn pixel(p: &Pixels, x: usize, y: usize) -> &[u8] {
    let i = (y * p.w as usize + x) * 4;
    &p.bgra[i..i + 4]
}

impl Identity {
    fn from_card(card: &Card) -> Option<Self> {
        let face = &card.face;
        let lines = &card.lines;
        let (size, left, top) = if card.tray { (46, 1, 6) } else { (36, 0, 0) };
        if face.w != face.h || !(size..=size * 4).contains(&face.w) || lines.w == 0 || lines.h < 32 || [face, lines].iter().any(|p| p.w > 1024 || p.h > 256 || p.bgra.len() != (p.w * p.h * 4) as usize)
        {
            return None;
        }
        let unit = |n: usize| (n * face.w as usize + size as usize / 2) / size as usize;
        let mut samples = Vec::with_capacity(SIDE * SIDE);
        for y in 6..6 + SIDE {
            for x in 6..6 + SIDE {
                let p = pixel(face, unit(left + x), unit(top + y));
                samples.push([p[0], p[1], p[2]]);
            }
        }
        let w = lines.w as usize;
        let h = if card.tray { lines.h as usize } else { lines.h as usize / 2 };
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for y in 0..h {
            for x in 0..w {
                if pixel(lines, x, y)[3] > 60 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        let (width, height) = (x1 - x0, y1 - y0);
        let mut ink = Vec::with_capacity(COLS * ROWS);
        for row in 0..ROWS {
            for col in 0..COLS {
                let (mut sum, mut n) = (0u32, 0u32);
                for y in row * height / ROWS..((row + 1) * height).div_ceil(ROWS) {
                    for x in col * width / COLS..((col + 1) * width).div_ceil(COLS) {
                        sum += pixel(lines, x0 + x, y0 + y)[3] as u32;
                        n += 1;
                    }
                }
                ink.push((sum / n) as u8);
            }
        }
        Some(Self { face: samples, ink, aspect: width as f32 / height as f32 })
    }

    fn matches(&self, other: &Self, tray: bool) -> bool {
        let ratio = self.aspect / other.aspect;
        if !(0.78..=1.28).contains(&ratio) {
            return false;
        }
        let (mut diff, mut total) = (0u32, 0u32);
        for (&a, &b) in self.ink.iter().zip(&other.ink) {
            diff += a.abs_diff(b) as u32;
            total += a as u32 + b as u32;
        }
        if total == 0 || diff * 100 > total * if tray { 32 } else { 12 } {
            return false;
        }
        // The two Weixin views can round an avatar origin a pixel apart.
        let shift = if tray { 2i32 } else { 0 };
        for dy in -shift..=shift {
            for dx in -shift..=shift {
                let mut error = 0u32;
                for y in 3..21 {
                    for x in 3..21 {
                        let a = self.face[y * SIDE + x];
                        let b = other.face[(y as i32 + dy) as usize * SIDE + (x as i32 + dx) as usize];
                        error += a.into_iter().zip(b).map(|(v, w)| v.abs_diff(w) as u32).sum::<u32>();
                    }
                }
                if error <= 18 * 18 * 3 * if tray { 10 } else { 3 } {
                    return true;
                }
            }
        }
        false
    }
}

impl Source {
    pub fn main(pid: u32) -> Option<Self> {
        if pid == 0 || !util::process_path(pid).is_some_and(|p| smooth_core::wechat::executable(&p)) {
            return None;
        }
        unread::client(pid, false)
    }

    pub fn on_desktop(self) -> bool {
        let h = util::hwnd(self.hwnd);
        wins::pid(h) == self.pid && unsafe { IsWindowVisible(h).as_bool() }
    }
}

impl Target {
    pub fn new(origin: Source, card: &Card) -> Option<Self> {
        Some(Self { origin, tray: card.tray, identity: Arc::new(Identity::from_card(card)?) })
    }

    pub(super) fn locate(&self, list: &List<'_>) -> Option<i32> {
        let marks = list.marks();
        let mut matches = marks.positions().filter(|&y| list.card(y, true).and_then(|c| Identity::from_card(&c)).is_some_and(|id| self.identity.matches(&id, self.tray)));
        let y = matches.next()?;
        matches.next().is_none().then_some(y)
    }

    /// Called only from the pill action. The caller owns cancellation.
    pub fn select_after_open(self, main: Source, live: Weak<()>) {
        if self.origin.pid != main.pid || (if self.tray { !self.origin.is_tray() } else { self.origin != main }) {
            return;
        }
        let end = Instant::now() + Duration::from_millis(900);
        util::thread("WeChat selection", move || {
            let valid = || Instant::now() < end && live.strong_count() != 0;
            let mut focused = false;
            let mut previous = None;
            while valid() {
                std::thread::sleep(Duration::from_millis(30));
                if wins::foreground() != main.hwnd {
                    if focused {
                        return;
                    }
                    continue;
                }
                focused = true;
                if interacting() {
                    return;
                }
                let Some((frame, dpi)) = main.frame() else {
                    previous = None;
                    continue;
                };
                let Some(list) = List::read(&frame, dpi) else {
                    previous = None;
                    continue;
                };
                let Some(y) = self.locate(&list) else {
                    previous = None;
                    continue;
                };
                // Two fresh frames must agree after restore and any list animation.
                if previous.replace((y, dpi)) != Some((y, dpi)) {
                    continue;
                }
                if valid() && !interacting() && main.available() {
                    let px = |v: i32| (v * dpi as i32 + 48) / 96;
                    select(main, POINT { x: px(140), y: px(y + 31) });
                }
                return;
            }
        });
    }
}

fn interacting() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_CONTROL, VK_SHIFT, VK_MENU, VK_RETURN, VK_ESCAPE].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) < 0 })
}

// Deliver a single press to the Qt client, never global mouse input. Reject
// overlays, modal dialogs, lost focus, captures and unexpected child windows.
fn select(main: Source, point: POINT) {
    let h = util::hwnd(main.hwnd);
    let mut screen = point;
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe {
        let tid = GetWindowThreadProcessId(h, None);
        if tid == 0
            || GetGUIThreadInfo(tid, &mut info).is_err()
            || !info.hwndCapture.is_invalid()
            || !info.hwndMenuOwner.is_invalid()
            || !IsWindowEnabled(h).as_bool()
            || !ClientToScreen(h, &mut screen).as_bool()
            || WindowFromPoint(screen) != h
            || GetForegroundWindow() != h
            || wins::pid(h) != main.pid
        {
            return;
        }
        press(h, point);
    }
}

fn press(h: HWND, point: POINT) {
    let pos = LPARAM(((point.y << 16) | point.x) as isize);
    unsafe {
        if PostMessageW(Some(h), WM_LBUTTONDOWN, WPARAM(1), pos).is_ok() {
            let _ = PostMessageW(Some(h), WM_LBUTTONUP, WPARAM(0), pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;

    #[test]
    fn no_click_on_inactive_window_and_one_pair_at_the_client_position() {
        // Our own message-only window. Never post to a real application in a test.
        unsafe {
            let h = CreateWindowExW(Default::default(), w!("STATIC"), None, WS_CHILD, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
            let main = Source { hwnd: util::id(h), pid: std::process::id() };
            let point = POINT { x: 140, y: 176 };
            let mut msg = MSG::default();
            let next = |m: &mut MSG| PeekMessageW(m, Some(h), WM_LBUTTONDOWN, WM_LBUTTONUP, PM_REMOVE).as_bool();
            select(main, point);
            assert!(!next(&mut msg));
            press(h, point);
            for (event, flags) in [(WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)] {
                assert!(next(&mut msg));
                assert_eq!((msg.hwnd, msg.message, msg.wParam.0, msg.lParam.0), (h, event, flags, 176 << 16 | 140));
            }
            assert!(!next(&mut msg));
            DestroyWindow(h).unwrap();
        }
    }
}
