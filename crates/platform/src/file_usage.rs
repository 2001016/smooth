//! On-demand, read-only file usage. Only an explicitly chosen local file is
//! registered for each query. Never ask Restart Manager to close anything.
use crate::bridge::{self, ArgusPage};
use crate::clipboard::{self, Clip};
use crate::util::{id, text};
use smooth_core::config::LocalTool;
use smooth_core::i18n::tr;
use windows::core::{s, w, BOOL, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::RestartManager::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, MessageBoxW, HWND_MESSAGE, IDRETRY, MB_ICONINFORMATION, MB_RETRYCANCEL, MB_SETFOREGROUND, WS_CHILD};

#[derive(Debug, PartialEq)]
pub(crate) enum Issue {
    Unsupported,
    Missing,
    Restricted,
    Windows(u32),
}

fn check(code: WIN32_ERROR) -> Result<(), Issue> {
    match code {
        ERROR_SUCCESS => Ok(()),
        ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => Err(Issue::Restricted),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Err(Issue::Missing),
        _ => Err(Issue::Windows(code.0)),
    }
}

fn ordinary_name(s: &str) -> bool {
    if s.is_empty() || s.ends_with(['.', ' ']) || s.contains([':', '/', '*', '?', '"', '<', '>', '|']) || s.chars().any(char::is_control) {
        return false;
    }
    // Windows recognises DOS device aliases even when given an extension.
    let name = s.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return false;
    }
    !name.strip_prefix("LPT").or_else(|| name.strip_prefix("COM")).is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
}

fn local_path(path: &str) -> bool {
    matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]) && path[3..].split('\\').all(ordinary_name)
}

// Check each ancestor before touching a child. A folder in a search result
// may have become a junction since indexing. Don't open the file for reading.
/// Do not revive a saved file-group entry after a file has disappeared or become a link.
pub fn ordinary_file(path: &str) -> bool {
    validate(path).is_ok()
}

pub(crate) fn validate(path: &str) -> Result<(), Issue> {
    const FIXED: u32 = 3;
    if !local_path(path) || unsafe { GetDriveTypeW(&HSTRING::from(&path[..3])) } != FIXED {
        return Err(Issue::Unsupported);
    }
    let skip = FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_UNPINNED | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    for n in path.match_indices('\\').skip(1).map(|(n, _)| n).chain([path.len()]) {
        let part = HSTRING::from(&path[..n]);
        let attrs = unsafe { GetFileAttributesW(&part) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            check(unsafe { GetLastError() })?;
            return Err(Issue::Missing);
        }
        if attrs & skip.0 != 0 || (attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0) != (n != path.len()) {
            return Err(Issue::Unsupported);
        }
    }
    Ok(())
}

struct Session(u32);
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = RmEndSession(self.0);
        }
    }
}

#[derive(Debug)]
struct Usage {
    apps: Vec<RM_PROCESS_INFO>,
    restricted: bool,
}

type ProcessKey = (u32, u32, u32);

fn identity(row: &RM_PROCESS_INFO) -> ProcessKey {
    let t = row.Process.ProcessStartTime;
    (row.Process.dwProcessId, t.dwHighDateTime, t.dwLowDateTime)
}

fn query(path: &str) -> Result<Usage, Issue> {
    validate(path)?;
    let mut handle = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    check(unsafe { RmStartSession(&mut handle, None, PWSTR(key.as_mut_ptr())) })?;
    let session = Session(handle);
    let path = HSTRING::from(path);
    check(unsafe { RmRegisterResources(session.0, Some(&[PCWSTR(path.as_ptr())]), None, None) })?;
    // Usually one call suffices. Bound both allocation and retries if the
    // set of users keeps changing while the system is enumerating it.
    let mut apps = vec![RM_PROCESS_INFO::default(); 8];
    for _ in 0..4 {
        let (mut needed, mut count, mut reasons) = (0, apps.len() as u32, 0);
        let status = unsafe { RmGetList(session.0, &mut needed, &mut count, Some(apps.as_mut_ptr()), &mut reasons) };
        if status == ERROR_MORE_DATA && needed > apps.len() as u32 && needed <= 4096 {
            apps.resize(needed as usize, RM_PROCESS_INFO::default());
            continue;
        }
        check(status)?;
        apps.truncate(count as usize);
        apps.sort_unstable_by_key(identity);
        apps.dedup_by_key(|row| identity(row));
        let restricted = reasons & (RmRebootReasonPermissionDenied.0 | RmRebootReasonSessionMismatch.0) as u32 != 0;
        return Ok(Usage { apps, restricted });
    }
    Err(Issue::Windows(ERROR_MORE_DATA.0))
}

fn line(s: &str) -> String {
    s.replace(|c: char| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'), " ")
}

const VISIBLE_ROWS: usize = 12;
const RADIO_BASE: i32 = 1000;

fn row_label(row: &RM_PROCESS_INFO) -> String {
    let name = line(&text(&row.strAppName));
    let pid = row.Process.dwProcessId;
    if name.trim().is_empty() {
        format!("PID {pid}")
    } else {
        format!("{name}     ·     PID {pid}")
    }
}

fn describe(result: &Result<Usage, Issue>) -> (String, String) {
    let restricted = tr("Access is limited. Results may be incomplete.");
    let usage = match result {
        Ok(u) => u,
        Err(e) => {
            let msg = match e {
                Issue::Unsupported => tr("Choose a regular file on a local fixed drive.").into(),
                Issue::Missing => tr("The file could not be found.").into(),
                Issue::Restricted => restricted.into(),
                Issue::Windows(n) => tr("File usage check failed (Windows error {}).").replace("{}", &n.to_string()),
            };
            return (msg, String::new());
        }
    };
    let mut detail: Vec<_> = usage.apps.iter().take(VISIBLE_ROWS).map(row_label).collect();
    if usage.apps.len() > detail.len() {
        detail.push(format!("…  (+{})", usage.apps.len() - detail.len()));
    }
    if usage.apps.is_empty() && !usage.restricted {
        detail.push(tr("No process was detected using this file.").into());
    }
    let note = if usage.restricted { restricted } else { tr("Windows may not list every process.") };
    (detail.join("\n"), note.into())
}

// Only the visible selection can supply a PID. Require the same start time
// in a fresh Restart Manager result to guard against reuse of a process ID.
fn selected_key(rows: &[RM_PROCESS_INFO], radio: i32) -> Option<ProcessKey> {
    let index = usize::try_from(radio.checked_sub(RADIO_BASE)?).ok()?;
    rows.get(index).map(identity)
}

fn pid_filter(key: ProcessKey, current: &Usage) -> Option<String> {
    let (pid, high, low) = key;
    if pid == 0 || (high, low) == (0, 0) {
        return None;
    }
    current.apps.iter().any(|row| identity(row) == key).then(|| format!("pid:{pid}"))
}

fn copy_filter(filter: String) -> bool {
    // The dialog is already closed. Give the clipboard a valid owner on this
    // worker, without borrowing an unrelated foreground window. Text is eager.
    unsafe {
        let Ok(owner) = CreateWindowExW(Default::default(), w!("STATIC"), None, WS_CHILD, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else {
            return false;
        };
        let written = clipboard::write(id(owner), &Clip::Text(filter));
        let _ = DestroyWindow(owner);
        written
    }
}

// Common Controls 6 is supplied by the application manifest. A build without
// resources still needs to start, so do not import the v6-only export at load time.
fn dialog(config: &TASKDIALOGCONFIG) -> Option<(i32, i32)> {
    type Dialog = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;
    static SHOW: std::sync::OnceLock<Option<Dialog>> = std::sync::OnceLock::new();
    let show = (*SHOW.get_or_init(|| unsafe {
        let dll = LoadLibraryExW(w!("comctl32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let proc = GetProcAddress(dll, s!("TaskDialogIndirect"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, Dialog>(proc))
    }))?;
    let (mut button, mut radio) = (0, 0);
    unsafe { show(config, &mut button, &mut radio, std::ptr::null_mut()) }.is_ok().then_some((button, radio))
}

/// Show on the caller's worker thread. The session ends before the user is
/// asked anything; refresh always starts from a fresh path check.
pub fn show(path: &str) {
    show_with_argus(path, None);
}

/// Opening Argus and copying a PID are independent, explicit actions. The
/// file name and the process list stay here, even when Argus is launched.
pub fn show_with_argus(path: &str, argus: Option<&LocalTool>) {
    const REFRESH: i32 = 101;
    const CLOSE: i32 = 102;
    const COPY: i32 = 103;
    const OPEN: i32 = 104;
    let argus = argus.filter(|tool| tool.configured());
    let title = HSTRING::from(format!("{}  ·  {}", smooth_core::APP, tr("Check file usage")));
    let file = HSTRING::from(line(path.rsplit('\\').next().unwrap_or(path)));
    let refresh = HSTRING::from(tr("Refresh"));
    let close = HSTRING::from(tr("Close"));
    let copy = HSTRING::from(tr("Copy PID filter"));
    let open = HSTRING::from(tr("Open Argus"));
    let actions = [
        TASKDIALOG_BUTTON { nButtonID: COPY, pszButtonText: PCWSTR(copy.as_ptr()) },
        TASKDIALOG_BUTTON { nButtonID: OPEN, pszButtonText: PCWSTR(open.as_ptr()) },
        TASKDIALOG_BUTTON { nButtonID: REFRESH, pszButtonText: PCWSTR(refresh.as_ptr()) },
        TASKDIALOG_BUTTON { nButtonID: CLOSE, pszButtonText: PCWSTR(close.as_ptr()) },
    ];
    let mut result = query(path);
    let mut status = String::new();
    let mut remembered = None;
    loop {
        let (body, note) = describe(&result);
        let apps = match &result {
            Ok(usage) if argus.is_some() => usage.apps.as_slice(),
            _ => &[],
        };
        let rows = &apps[..apps.len().min(VISIBLE_ROWS)];
        let buttons = if rows.is_empty() { &actions[2..] } else { &actions[..] };
        let labels: Vec<_> = rows.iter().map(|row| HSTRING::from(row_label(row).replace('&', "&&"))).collect();
        let radios: Vec<_> = labels.iter().enumerate().map(|(i, label)| TASKDIALOG_BUTTON { nButtonID: RADIO_BASE + i as i32, pszButtonText: PCWSTR(label.as_ptr()) }).collect();
        let mut flags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_CAN_BE_MINIMIZED;
        let mut default_radio = 0;
        let mut content = status.clone();
        let mut footer = note.clone();
        if rows.is_empty() {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(&body);
        } else {
            if let Some(index) = rows.iter().position(|row| rows.len() == 1 || Some(identity(row)) == remembered) {
                default_radio = RADIO_BASE + index as i32;
            } else {
                flags |= TDF_NO_DEFAULT_RADIO_BUTTON;
                if !content.is_empty() {
                    content.push('\n');
                }
                content.push_str(tr("Select a process to copy its PID filter."));
            }
            if apps.len() > rows.len() {
                content.push_str(&format!("  …  (+{})", apps.len() - rows.len()));
            }
            footer.push('\n');
            footer.push_str(tr("In Argus, press Ctrl+1, then Ctrl+F and paste. Check the full PID."));
        }
        let content = HSTRING::from(content);
        let footer = HSTRING::from(footer);
        let config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            dwFlags: flags,
            pszWindowTitle: PCWSTR(title.as_ptr()),
            pszMainInstruction: PCWSTR(file.as_ptr()),
            pszContent: if content.is_empty() { PCWSTR::null() } else { PCWSTR(content.as_ptr()) },
            pszFooter: if footer.is_empty() { PCWSTR::null() } else { PCWSTR(footer.as_ptr()) },
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: CLOSE,
            cRadioButtons: radios.len() as u32,
            pRadioButtons: if radios.is_empty() { std::ptr::null() } else { radios.as_ptr() },
            nDefaultRadioButton: default_radio,
            ..Default::default()
        };
        let (button, radio) = dialog(&config).unwrap_or_else(|| {
            let fallback = HSTRING::from(format!("{file}\n\n{body}\n\n{note}"));
            let retry = unsafe { MessageBoxW(None, &fallback, &title, MB_RETRYCANCEL | MB_ICONINFORMATION | MB_SETFOREGROUND) == IDRETRY };
            (if retry { REFRESH } else { CLOSE }, 0)
        });
        status.clear();
        remembered = selected_key(rows, radio);
        match button {
            REFRESH => result = query(path),
            OPEN if !rows.is_empty() => {
                let Some(tool) = argus else { return };
                status = match bridge::launch_argus_page(&tool.path, &tool.sha256, ArgusPage::Processes) {
                    Ok(()) => return,
                    Err(bridge::Error::Changed) => tr("Program changed. Select it again in Settings."),
                    Err(bridge::Error::Busy) => tr("The local tool is busy."),
                    Err(_) => tr("That did not work"),
                }
                .into();
            }
            COPY if !rows.is_empty() => {
                let Some(key) = remembered else { continue };
                result = query(path);
                status = match result.as_ref().ok().and_then(|usage| pid_filter(key, usage)) {
                    Some(filter) if copy_filter(filter.clone()) => format!("{}  ·  {filter}", tr("Copied")),
                    Some(_) => tr("That did not work").into(),
                    None => tr("The process changed. Refresh and select it again.").into(),
                };
            }
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_special_paths_before_windows_access() {
        assert!(local_path(r"D:\项目 A & B\成本.xlsm"));
        for path in [r"\\host\share\a", r"\\?\D:\file", r"\\.\NUL", r"C:drive", r"C:\dir\..\a", r"C:\foo:stream", r"C:\con.txt", r"D:\A\Lpt2.xls", r"D:\file.", r"C:\.", r"C:\dir\", "C:\\a\0b"] {
            assert!(!local_path(path), "{path:?}");
        }
    }
    #[test]
    fn missing_restricted_and_empty_are_distinct() {
        assert_eq!(check(ERROR_ACCESS_DENIED), Err(Issue::Restricted));
        assert_eq!(check(ERROR_PATH_NOT_FOUND), Err(Issue::Missing));
        assert_eq!(check(ERROR_TIMEOUT), Err(Issue::Windows(1460)));
        let none = describe(&Ok(Usage { apps: vec![], restricted: false }));
        let limited = describe(&Ok(Usage { apps: vec![], restricted: true }));
        assert!(!none.0.is_empty());
        assert!(limited.0.is_empty() && !limited.1.is_empty());
        assert_ne!(none, describe(&Err(Issue::Missing)));
        assert_ne!(none, describe(&Err(Issue::Restricted)));
    }
    #[test]
    fn file_and_process_text_cannot_add_rows() {
        assert_eq!(line("a\nb\u{202e}c"), "a b c");
        let mut row = RM_PROCESS_INFO::default();
        row.Process.dwProcessId = 420;
        let mut later = row;
        later.Process.ProcessStartTime.dwLowDateTime = 1;
        assert_ne!(identity(&row), identity(&later));
        let result = describe(&Ok(Usage { apps: vec![row], restricted: true }));
        assert!(result.0.contains("PID 420") && !result.1.is_empty());
    }
    #[test]
    fn argus_filter_uses_only_the_selected_numeric_pid() {
        let mut first = RM_PROCESS_INFO::default();
        first.Process.dwProcessId = 12;
        first.Process.ProcessStartTime.dwLowDateTime = 1;
        let mut second = first;
        second.Process.dwProcessId = 1234;
        for (dest, unit) in second.strAppName.iter_mut().zip(r"C:\private\name & pid:123".encode_utf16()) {
            *dest = unit;
        }
        let visible = [first, second];
        let fresh = Usage { apps: vec![second, first], restricted: false };
        let selected = selected_key(&visible, RADIO_BASE + 1).unwrap();
        assert_eq!(pid_filter(selected, &fresh).as_deref(), Some("pid:1234"));
        for radio in [i32::MIN, 0, RADIO_BASE - 1, RADIO_BASE + 2, i32::MAX] {
            assert_eq!(selected_key(&visible, radio), None);
        }
    }
    #[test]
    fn argus_filter_rejects_missing_unknown_or_reused_processes() {
        let mut row = RM_PROCESS_INFO::default();
        row.Process.dwProcessId = 101;
        row.Process.ProcessStartTime.dwHighDateTime = 2;
        row.Process.ProcessStartTime.dwLowDateTime = 99;
        let fresh = Usage { apps: vec![row], restricted: true };
        for key in [(102, 2, 99), (101, 1, 99), (101, 2, 98)] {
            assert_eq!(pid_filter(key, &fresh), None);
        }
        assert_eq!(pid_filter(identity(&row), &Usage { apps: vec![], restricted: false }), None);
        row.Process.dwProcessId = 0;
        assert_eq!(pid_filter(identity(&row), &Usage { apps: vec![row], restricted: false }), None);
        row.Process.dwProcessId = 101;
        row.Process.ProcessStartTime = FILETIME::default();
        assert_eq!(pid_filter(identity(&row), &Usage { apps: vec![row], restricted: false }), None);
    }
    #[test]
    fn live_query_tracks_only_the_test_file_and_releases_the_session() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = std::env::temp_dir();
        let pid = std::process::id();
        let path = temp.join(format!("Smooth 占用 & A-{pid}-{}.txt", crate::util::now()));
        let Some(name) = path.to_str() else { return };
        // Some machines redirect the test directory to a share or a junction.
        if validate(name) != Err(Issue::Missing) {
            return;
        }
        let handle = std::fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(&path).unwrap();
        let during = query(name);
        drop(handle);
        let after = query(name);
        std::fs::remove_file(&path).unwrap();
        let holds = |u: Usage| u.apps.iter().any(|p| p.Process.dwProcessId == pid);
        let during = during.unwrap();
        let after = after.unwrap();
        let key = identity(during.apps.iter().find(|p| p.Process.dwProcessId == pid).unwrap());
        assert_eq!(pid_filter(key, &during), Some(format!("pid:{pid}")));
        assert_eq!(pid_filter(key, &after), None);
        assert!(holds(during));
        assert!(!holds(after));
        assert_eq!(validate(name), Err(Issue::Missing));
        assert_eq!(validate(temp.to_str().unwrap()), Err(Issue::Unsupported));
    }
}
