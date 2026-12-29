//! A native read-only window with a bounded in-memory snapshot and an independent message loop.
use super::{Pixels, View};
use smooth_core::i18n::tr;
use std::cell::RefCell;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("Smooth.LocalPreview");
const EDIT: i32 = 42;
thread_local! {static IMAGE:RefCell<Option<Pixels>>=const {RefCell::new(None)};}

pub(super) fn activate() {
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, None) {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == std::process::id() {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
        }
    }
}

fn on_resize(hwnd: HWND) {
    unsafe {
        let mut r = RECT::default();
        if let Ok(edit) = GetDlgItem(Some(hwnd), EDIT) {
            let _ = GetClientRect(hwnd, &mut r);
            let _ = MoveWindow(edit, 16, 14, (r.right - 32).max(1), (r.bottom - 28).max(1), true);
        }
    }
}

unsafe extern "system" fn messages(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE => on_resize(hwnd),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                FillRect(dc, &r, GetSysColorBrush(COLOR_WINDOW));
                IMAGE.with(|data| {
                    let Ok(borrow) = data.try_borrow() else {
                        return;
                    };
                    let Some(p) = borrow.as_ref() else {
                        return;
                    };
                    let sw = p.w as i32;
                    let sh = p.h as i32;
                    let scale = ((r.right - 24) as f64 / f64::from(sw)).min((r.bottom - 24) as f64 / f64::from(sh)).clamp(0., 1.);
                    let width = (f64::from(sw) * scale) as i32;
                    let height = (f64::from(sh) * scale) as i32;
                    let info = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: sw,
                            biHeight: -sh,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    SetStretchBltMode(dc, HALFTONE);
                    StretchDIBits(dc, (r.right - width) / 2, (r.bottom - height) / 2, width, height, 0, 0, sw, sh, Some(p.bgra.as_ptr().cast()), &info, DIB_RGB_COLORS, SRCCOPY);
                });
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

struct PreviewWindow {
    handle: HWND,
    font: HFONT,
}

impl Drop for PreviewWindow {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.handle)).as_bool() {
                let _ = DestroyWindow(self.handle);
            }
            if !self.font.0.is_null() {
                let _ = DeleteObject(self.font.into());
            }
        }
        IMAGE.with(|image| {
            image.replace(None);
        });
    }
}

fn create(title: &str, view: View) -> Result<PreviewWindow> {
    unsafe {
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW { style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(messages), hInstance: module, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: CLASS, ..Default::default() };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(windows::core::Error::from_thread());
        }
        let desktop = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let width = (desktop.0 * 3 / 4).clamp(360, 1180);
        let height = (desktop.1 * 4 / 5).clamp(280, 1120);
        let safe = title.replace(['\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'], "");
        let caption = HSTRING::from(format!("{}  ·  {}   |   {}   ·   Esc {}", tr("Quick preview"), safe, tr("Read-only excerpt"), tr("Close")));
        let handle = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            &caption,
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            (desktop.0 - width) / 2,
            (desktop.1 - height) / 2,
            width,
            height,
            None,
            None,
            Some(module),
            None,
        )?;
        let mut window = PreviewWindow { handle, font: HFONT::default() };
        match view {
            View::Bitmap(p) => IMAGE.with(|image| {
                image.replace(Some(p));
            }),
            View::Text(t) => {
                let style = WS_CHILD | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32);
                let text = HSTRING::from(t.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n"));
                let edit = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("EDIT"), &text, style, 0, 0, 0, 0, Some(handle), Some(HMENU(EDIT as *mut _)), Some(module), None)?;
                let dpi = GetDpiForWindow(handle) as i32;
                window.font = CreateFontW(-(dpi * 12 / 72), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI"));
                if !window.font.0.is_null() {
                    SendMessageW(edit, WM_SETFONT, Some(WPARAM(window.font.0 as usize)), Some(LPARAM(1)));
                }
                on_resize(handle);
            }
        }
        Ok(window)
    }
}

pub(super) fn display(title: &str, view: View) -> Result<()> {
    let window = create(title, view)?;
    unsafe {
        let _ = ShowWindow(window.handle, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window.handle);
        if let Ok(edit) = GetDlgItem(Some(window.handle), EDIT) {
            let _ = SetFocus(Some(edit));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE.0 as usize {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_window_is_read_only_and_releases_the_image() -> Result<()> {
        unsafe {
            let text = create("示例文档.txt", View::Text("甲\n乙".into()))?;
            let edit = GetDlgItem(Some(text.handle), EDIT)?;
            assert_ne!(GetWindowLongW(edit, GWL_STYLE) & ES_READONLY, 0);
            assert!(GetWindowTextLengthW(edit) >= 3);
            assert!(!IsWindowVisible(text.handle).as_bool());
            drop(text);
            let image = create("示例图.bmp", View::Bitmap(Pixels { w: 1, h: 1, bgra: vec![255; 4] }))?;
            assert!(IMAGE.with(|p| p.borrow().is_some()));
            drop(image);
            assert!(IMAGE.with(|p| p.borrow().is_none()));
        }
        Ok(())
    }
}
