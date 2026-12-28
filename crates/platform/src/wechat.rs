//! Local Weixin 4 previews never open a chat. Only an explicit pill click
//! starts selection, and only within the verified foreground client.
mod jump;
mod row;
mod unread;

use crate::{image::Pixels, tray, util, wins, Post};
pub use jump::Target;
pub use row::Card;
use row::{List, Marks};
use smooth_core::wechat::PREVIEW_WAIT;
use std::collections::HashMap;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub hwnd: isize,
    pub pid: u32,
}

impl Source {
    pub fn of(w: &wins::Win) -> Option<Self> {
        (!w.minimized && smooth_core::wechat::executable(&w.exe) && main_title(&w.title)).then_some(Self { hwnd: w.hwnd, pid: w.pid })
    }

    fn available(self) -> bool {
        let h = util::hwnd(self.hwnd);
        let mut name = [0; 64];
        unsafe {
            if self.pid == 0 || wins::pid(h) != self.pid || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return false;
            }
            let len = GetClassNameW(h, &mut name);
            let class = String::from_utf16_lossy(&name[..len.max(0) as usize]);
            class.starts_with("Qt") && class.ends_with("QWindowIcon") && main_title(&wins::title(self.hwnd)) && util::process_path(self.pid).is_some_and(|path| smooth_core::wechat::executable(&path))
        }
    }

    fn frame(self) -> Option<(Pixels, u32)> {
        if !self.available() {
            return None;
        }
        let h = util::hwnd(self.hwnd);
        let dpi = unsafe { GetDpiForWindow(h) };
        if !(96..=384).contains(&dpi) {
            return None;
        }
        let mut r = RECT::default();
        unsafe { GetClientRect(h, &mut r) }.ok()?;
        let px = |d: i32| (d * dpi as i32 + 48) / 96;
        if r.right < px(540) || r.bottom < px(340) {
            return None;
        }
        let pixels = strip(h, px(row::WIDTH), r.bottom.min(px(row::HEIGHT)))?;
        if !self.available() {
            return None;
        }
        Some((pixels, dpi))
    }

    fn read(self, before: Option<&Marks>, dark: bool) -> Option<(Marks, Option<Card>)> {
        let (pixels, dpi) = self.frame()?;
        let list = List::read(&pixels, dpi)?;
        let marks = list.marks();
        let card = before.and_then(|old| marks.new_row(old)).and_then(|y| list.card(y, dark));
        Some((marks, card))
    }
}

fn main_title(s: &str) -> bool {
    matches!(s, "微信" | "WeChat" | "Weixin")
}

// Print only into a narrow memory bitmap. No screen DC, temporary files or OCR service.
// PW_CLIENTONLY | PW_RENDERFULLCONTENT is required for the Qt compositor.
fn strip(hwnd: HWND, w: i32, h: i32) -> Option<Pixels> {
    let info =
        BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        let mut result = None;
        if !dc.is_invalid() && !bits.is_null() {
            let prev = SelectObject(dc, bitmap.into());
            if !prev.is_invalid() {
                if PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(3)).as_bool() && GdiFlush().as_bool() {
                    // A 32-bit top-down DIB has exactly four bytes per pixel with no row padding.
                    let bytes = std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize);
                    result = Some(Pixels { w: w as u32, h: h as u32, bgra: bytes.to_vec() });
                }
                SelectObject(dc, prev);
            }
        }
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        result
    }
}

pub struct Preview {
    pub source: Source,
    pub when: Instant,
    pub card: Card,
}

enum Request {
    List { source: Source, signal: Option<Instant>, dark: bool, first: bool },
    Tray { source: Source, icon: tray::Icon, when: Instant, dark: bool, live: Weak<()> },
}

/// A bounded queue; a slow or unresponsive client cannot block the shell's UI thread.
pub struct Reader {
    tx: SyncSender<Request>,
    last: HashMap<Source, Instant>,
}

impl Reader {
    pub fn start(post: Post<Preview>) -> Self {
        let (tx, rx) = sync_channel::<Request>(4);
        util::thread("wechat preview", move || {
            let mut known: HashMap<Source, Marks> = HashMap::new();
            for request in rx {
                let (source, signal, dark, first) = match request {
                    Request::List { source, signal, dark, first } => (source, signal, dark, first),
                    Request::Tray { source, icon, when, dark, live } => {
                        if let Some(card) = unread::request(source, &icon, when, live, dark) {
                            post(Preview { source, when, card });
                        }
                        continue;
                    }
                };
                if known.len() > 8 {
                    known.clear();
                }
                // The flash can come slightly before the client's next frame.
                if let Some(when) = signal {
                    if when.elapsed() >= PREVIEW_WAIT {
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(110).saturating_sub(when.elapsed()));
                }
                let before = known.remove(&source);
                let mut read = source.read(signal.and(before.as_ref()), dark);
                // A slow repaint gets one more chance within the original deadline.
                // Compare both frames with the same baseline, never the first attempt.
                if let Some(when) = signal.filter(|_| first && before.is_some() && read.as_ref().is_none_or(|(_, c)| c.is_none())) {
                    std::thread::sleep(Duration::from_millis(340).saturating_sub(when.elapsed()));
                    if when.elapsed() < PREVIEW_WAIT {
                        read = source.read(before.as_ref(), dark).or(read);
                    }
                }
                let Some((new, card)) = read else { continue };
                if let (Some(when), Some(card)) = (signal, card) {
                    post(Preview { source, when, card });
                }
                known.insert(source, new);
            }
        });
        Self { tx, last: HashMap::new() }
    }

    /// Seed on the first window list and when leaving the client. Never replay existing unread rows.
    pub fn baseline(&mut self, source: Source) {
        if self.tx.try_send(Request::List { source, signal: None, dark: false, first: false }).is_ok() {
            self.last.remove(&source);
        }
    }

    /// During a long blink, only an actual subsequent row change can refresh the pill.
    pub fn signal(&mut self, source: Source, dark: bool, fresh: bool, now: Instant) -> bool {
        self.last.retain(|_, t| now.duration_since(*t) < Duration::from_millis(1250));
        if !fresh && self.last.contains_key(&source) {
            return false;
        }
        if self.tx.try_send(Request::List { source, signal: Some(now), dark, first: fresh }).is_err() {
            return false;
        }
        self.last.insert(source, now);
        true
    }

    /// The UI owns the ticket. Cancelling a wait also invalidates queued tray work.
    pub fn unread(&self, source: Source, icon: &tray::Icon, dark: bool, when: Instant) -> Option<Arc<()>> {
        let ticket = Arc::new(());
        self.tx.try_send(Request::Tray { source, icon: icon.clone(), when, dark, live: Arc::downgrade(&ticket) }).ok()?;
        Some(ticket)
    }
}
