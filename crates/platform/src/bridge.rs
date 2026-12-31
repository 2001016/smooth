//! Local integrations run only on workers. File searches can also follow a
//! settled query when explicitly enabled. No shell, downloads or query logs.
pub mod follow;
use crate::files::local::{Kind, Query};
use crate::files::Hit;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Arke,
    Argus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unconfigured,
    InvalidPath,
    Changed,
    UnsupportedQuery,
    Unavailable,
    Busy,
    Timeout,
    Failed,
}

#[derive(Debug, PartialEq)]
pub struct Search {
    pub hits: Vec<Hit>,
    pub more: bool,
}

const MAX_EXE: u64 = 96 * 1024 * 1024;
const MAX_REPLY: usize = 512 * 1024;
const LIMIT: usize = 128;
static ARKE: Mutex<()> = Mutex::new(());
static LOCATE: Mutex<()> = Mutex::new(());
static ARGUS: Mutex<()> = Mutex::new(());

fn ordinary(part: &str) -> bool {
    if part.is_empty() || part.ends_with(['.', ' ']) || part.contains([':', '/', '*', '?', '"', '<', '>', '|']) || part.chars().any(char::is_control) {
        return false;
    }
    let base = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(base.as_str(), "NUL" | "AUX" | "CON" | "PRN" | "CONIN$" | "CONOUT$")
        && !base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT")).is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
}

fn local(s: &str) -> bool {
    matches!(s.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]) && s.len() <= 4096 && s[3..].split('\\').all(ordinary)
}

/// Validate the ancestors first: do not probe a redirected child or hydrate a
/// cloud placeholder. The project rules also exclude private and hidden trees.
fn check_path(s: &str, project: bool) -> Result<bool, Error> {
    const FIXED: u32 = 3;
    if !local(s) || unsafe { GetDriveTypeW(&HSTRING::from(&s[..3])) } != FIXED {
        return Err(Error::InvalidPath);
    }
    let skip = FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_UNPINNED;
    let mut folder = false;
    for end in s.match_indices('\\').skip(1).map(|(i, _)| i).chain([s.len()]) {
        let prefix = &s[..end];
        let name = prefix.rsplit('\\').next().unwrap_or_default();
        let attrs = unsafe { GetFileAttributesW(&HSTRING::from(prefix)) };
        folder = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        if attrs == INVALID_FILE_ATTRIBUTES || attrs & skip.0 != 0 || (end != s.len() && !folder) {
            return Err(Error::InvalidPath);
        }
        if project && (attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM).0 != 0 || name.starts_with('.') || name.eq_ignore_ascii_case("AppData") || prefix[3..].eq_ignore_ascii_case("Windows")) {
            return Err(Error::InvalidPath);
        }
    }
    Ok(folder)
}

/// The read handle denies replacement until the process has been created.
/// Explicit approval of the source is still needed: first pinning is not a signature check.
fn inspect(tool: Tool, exe: &str) -> Result<(String, File), Error> {
    if exe.is_empty() {
        return Err(Error::Unconfigured);
    }
    let filename = match tool {
        Tool::Arke => "arke.exe",
        Tool::Argus => "argus.exe",
    };
    if !exe.rsplit('\\').next().is_some_and(|n| n.eq_ignore_ascii_case(filename)) || check_path(exe, false)? {
        return Err(Error::InvalidPath);
    }
    let file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(exe).map_err(|_| Error::InvalidPath)?;
    let size = file.metadata().map_err(|_| Error::InvalidPath)?.len();
    if !(64..=MAX_EXE).contains(&size) {
        return Err(Error::InvalidPath);
    }
    let mut content = Vec::new();
    content.try_reserve_exact(size as usize).map_err(|_| Error::Failed)?;
    (&file).take(size + 1).read_to_end(&mut content).map_err(|_| Error::Failed)?;
    if content.len() as u64 != size || !content.starts_with(b"MZ") {
        return Err(Error::InvalidPath);
    }
    let off = u32::from_le_bytes(content[60..64].try_into().unwrap()) as usize;
    if content.get(off..off.saturating_add(4)) != Some(b"PE\0\0") {
        return Err(Error::InvalidPath);
    }
    let sha = crate::util::sha256(&content);
    if sha.len() != 64 {
        return Err(Error::Failed);
    }
    Ok((sha, file))
}

pub fn fingerprint(tool: Tool, exe: &str) -> Result<String, Error> {
    inspect(tool, exe).map(|(sha, _)| sha)
}

fn verified(tool: Tool, exe: &str, sha256: &str) -> Result<(Command, File), Error> {
    if sha256.is_empty() || exe.is_empty() {
        return Err(Error::Unconfigured);
    }
    let (actual, guard) = inspect(tool, exe)?;
    if !actual.eq_ignore_ascii_case(sha256) {
        return Err(Error::Changed);
    }
    Ok((local_command(exe)?, guard))
}

fn local_command(exe: &str) -> Result<Command, Error> {
    let mut cmd = Command::new(exe);
    cmd.current_dir(Path::new(exe).parent().ok_or(Error::InvalidPath)?).creation_flags(CREATE_NO_WINDOW.0);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Do not forward credentials or project-specific environment variables.
    cmd.env_clear();
    for key in [
        "SystemRoot",
        "SystemDrive",
        "windir",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "USERNAME",
        "USERDOMAIN",
        "COMPUTERNAME",
        "HOMEDRIVE",
        "HOMEPATH",
        "PUBLIC",
        "ALLUSERSPROFILE",
        "OS",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
        "COMSPEC",
        "PATHEXT",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    if let Ok(win) = std::env::var("SystemRoot") {
        cmd.env("PATH", format!(r"{win}\System32;{win}"));
    }
    Ok(cmd)
}

/// Only documented Argus pages can be requested. No arbitrary arguments,
/// paths, process names or user queries are forwarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgusPage {
    Processes,
    Performance,
    Services,
    Startup,
    Network,
}
impl ArgusPage {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Processes => "processes",
            Self::Performance => "performance",
            Self::Services => "services",
            Self::Startup => "startup",
            Self::Network => "network",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Processes => "Ctrl+1",
            Self::Performance => "Ctrl+2",
            Self::Services => "Ctrl+3",
            Self::Startup => "Ctrl+4",
            Self::Network => "Ctrl+5",
        }
    }
}

pub fn launch_argus(exe: &str, sha256: &str) -> Result<(), Error> {
    start_argus(exe, sha256, None).map(|_| ())
}

pub fn launch_argus_page(exe: &str, sha256: &str, page: ArgusPage) -> Result<(), Error> {
    start_argus(exe, sha256, Some(page)).map(|_| ())
}

/// Older Argus only activates the existing instance on a second launch.
/// Report a quick handoff so the caller can show that page's keyboard shortcut.
pub fn start_argus(exe: &str, sha256: &str, page: Option<ArgusPage>) -> Result<bool, Error> {
    let _lock = ARGUS.try_lock().map_err(|_| Error::Busy)?;
    let (mut cmd, _guard) = verified(Tool::Argus, exe, sha256)?;
    if let Some(page) = page {
        cmd.args(["--page", page.slug()]);
    }
    let mut process = cmd.spawn().map_err(|_| Error::Failed)?;
    let wait = if page.is_some() { 750 } else { 250 };
    for _ in 0..wait / 50 {
        std::thread::sleep(Duration::from_millis(50));
        if let Some(status) = process.try_wait().map_err(|_| Error::Failed)? {
            return if status.success() { Ok(true) } else { Err(Error::Failed) };
        }
    }
    Ok(false)
}

// Follow Arke's own account-level switches, even after the user changes
// them while Smooth is open. Never execute a command read from the registry.
fn selected_handler(exe: &str, home: bool) -> bool {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let (key, args) =
        if home { (r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command", "--home") } else { (r"Software\Classes\Folder\shell\open\command", r#""%1""#) };
    !exe.is_empty() && crate::util::reg_text(HKEY_CURRENT_USER, key, "").is_some_and(|s| s.eq_ignore_ascii_case(&format!("\"{exe}\" {args}")))
}

/// If Smooth received Win+E instead of Windows, honor the registered
/// handler. False means that Windows should handle the shortcut normally.
pub fn arke_home(exe: &str, sha256: &str) -> Result<bool, Error> {
    if !selected_handler(exe, true) {
        return Ok(false);
    }
    let (mut cmd, _guard) = verified(Tool::Arke, exe, sha256)?;
    if check_window(exe)? != Some(true) {
        cmd.arg("--new-window");
    }
    cmd.arg("--home");
    activate_arke(cmd).map(|_| true)
}

fn activate_arke(mut cmd: Command) -> Result<(), Error> {
    let mut process = cmd.spawn().map_err(|_| Error::Failed)?;
    std::thread::sleep(Duration::from_millis(250));
    match process.try_wait() {
        Ok(None) => Ok(()),
        Ok(Some(status)) if status.success() => Ok(()),
        _ => Err(Error::Failed),
    }
}

/// None for no existing window. A restored but invisible window may still
/// acknowledge requests without displaying the target directory.
fn check_window(exe: &str) -> Result<Option<bool>, Error> {
    match unsafe { FindWindowW(w!("ArkeWindow"), None) } {
        Ok(hwnd) => {
            let owner = crate::util::process_path(crate::wins::pid(hwnd)).ok_or(Error::Unavailable)?;
            if !owner.eq_ignore_ascii_case(exe) {
                return Err(Error::Changed);
            }
            Ok(Some(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() }))
        }
        Err(_) => Ok(None),
    }
}

/// Arke v1 only confirms acceptance, not that selection has completed.
pub fn locate(exe: &str, sha256: &str, path: &str) -> Result<(), Error> {
    open_arke(exe, sha256, path, OpenMode::Locate)
}

/// Recheck a directory result at activation. A stale folder hit must never
/// become an instruction to execute a file now occupying that path.
pub fn open_folder(exe: &str, sha256: &str, path: &str) -> Result<(), Error> {
    if !Path::new(path).is_dir() {
        return Err(Error::InvalidPath);
    }
    // Search explicitly targets the bound application, independently of
    // Windows' default verb. This also works in Arke portable mode.
    open_arke(exe, sha256, path, OpenMode::Folder)
}

/// "Show in folder" selects the directory itself instead of browsing inside it.
pub fn reveal(exe: &str, sha256: &str, path: &str) -> Result<(), Error> {
    if !selected_handler(exe, false) || !local(path) {
        crate::util::reveal(path);
        return Ok(());
    }
    open_arke(exe, sha256, path, OpenMode::Reveal)
}
#[derive(Clone, Copy, PartialEq)]
enum OpenMode {
    Locate,
    Folder,
    Reveal,
}

fn open_request(path: &str, mode: OpenMode, folder: bool) -> Result<Value, Error> {
    if !folder && mode == OpenMode::Folder {
        return Err(Error::InvalidPath);
    }
    if mode == OpenMode::Reveal && folder {
        let p = Path::new(path);
        let dir = p.parent().and_then(Path::to_str).ok_or(Error::InvalidPath)?;
        let name = p.file_name().and_then(|s| s.to_str()).ok_or(Error::InvalidPath)?;
        return Ok(json!({"v":1, "cmd":"open", "path":dir, "select":[name],"new_tab":true}));
    }
    Ok(json!({"v":1, "cmd":"open", "path":path, "new_tab":true}))
}
fn open_arke(exe: &str, sha256: &str, path: &str, mode: OpenMode) -> Result<(), Error> {
    let _lock = LOCATE.try_lock().map_err(|_| Error::Busy)?;
    let (cmd, _guard) = verified(Tool::Arke, exe, sha256)?;
    let visible = check_window(exe)?;
    let request = open_request(path, mode, check_path(path, false)?)?;
    if mode == OpenMode::Folder && visible == Some(false) {
        let mut cmd = cmd;
        cmd.args(["--new-window", path]);
        return activate_arke(cmd);
    }
    let reply = request_api(cmd, request, Duration::from_secs(25))?;
    if reply["ok"] != true {
        return Err(Error::Failed);
    }
    Ok(())
}

/// Do not forward command syntax, paths, URLs or content expressions to another program.
pub fn plain_name(plain: &str) -> bool {
    plain.len() <= 512 && plain.chars().any(char::is_alphanumeric) && plain.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '.' | '-' | '_'))
}

fn search_request(root: &str, query: &str, kind: Kind) -> Result<Value, Error> {
    if !local(root) || Query::project("", root, kind).empty() {
        return Err(Error::InvalidPath);
    }
    let plain = query.trim();
    if !plain_name(plain) {
        return Err(Error::UnsupportedQuery);
    }
    let mut name = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let exts = match kind {
        Kind::Excel => "xls;xlsx;xlsm;xlsb;xlt;xltx;xltm;csv",
        Kind::Word => "doc;docx;docm;dot;dotx;dotm;rtf",
        Kind::Image => "jpg;jpeg;png;gif;webp;tif;tiff;bmp;svg;ico;heic;heif;avif;jfif",
        Kind::Pdf => "pdf",
        Kind::All | Kind::Folder => "",
    };
    if !exts.is_empty() {
        name = format!("{name} ext:{exts}");
    }
    let mut req = json!({"v":1,"cmd":"search","scope":"folder","path":root,"query":name,"limit":LIMIT});
    if kind != Kind::All {
        req["kind"] = if kind == Kind::Folder { "folder" } else { "file" }.into();
    }
    Ok(req)
}

pub fn search(exe: &str, sha256: &str, root: &str, query: &str, kind: Kind) -> Result<Search, Error> {
    let _lock = ARKE.try_lock().map_err(|_| Error::Busy)?;
    let request = search_request(root, query, kind)?;
    let (cmd, _guard) = verified(Tool::Arke, exe, sha256)?;
    check_window(exe)?;
    if !resident(exe)? {
        return Err(Error::Unavailable);
    }
    if !check_path(root, true)? {
        return Err(Error::InvalidPath);
    }
    let reply = request_api(cmd, request, Duration::from_secs(6))?;
    validate_hits(&reply, root, query, kind)
}

/// A portable Arke can serve requests without a window. Check the executable
/// in our own logon session before sending a name through its versioned CLI.
/// Only read paths for processes with a matching executable name. No data from their windows.
fn resident(exe: &str) -> Result<bool, Error> {
    resident_tool(exe, "arke.exe")
}
fn resident_tool(exe: &str, name: &str) -> Result<bool, Error> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::{Diagnostics::ToolHelp::*, RemoteDesktop::ProcessIdToSessionId};
    // SAFETY: the snapshot handle lives through enumeration, the entry and
    // session IDs are writable, and the single handle is closed before return.
    unsafe {
        let mut ours = 0;
        ProcessIdToSessionId(std::process::id(), &mut ours).map_err(|_| Error::Unavailable)?;
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|_| Error::Unavailable)?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut next = Process32FirstW(list, &mut entry);
        let mut found = Ok(false);
        while next.is_ok() {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let mut session = 0;
            if len == name.len() && String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(name) && ProcessIdToSessionId(entry.th32ProcessID, &mut session).is_ok() && session == ours {
                if !crate::util::process_path(entry.th32ProcessID).is_some_and(|path| path.eq_ignore_ascii_case(exe)) {
                    found = Err(Error::Changed);
                    break;
                }
                found = Ok(true);
            }
            next = Process32NextW(list, &mut entry);
        }
        let _ = CloseHandle(list);
        found
    }
}

/// The worker owns one query, not one thread per directory. The guard keeps
/// the pinned executable read-only for the batch. Cancellation stops further
/// requests without terminating a resident the user might now be using.
pub fn search_folders(exe: &str, sha256: &str, roots: &[String], query: &str, kind: Kind, files_only: bool, cancelled: &std::sync::atomic::AtomicBool) -> Result<Search, Error> {
    use std::sync::atomic::Ordering::Relaxed;
    let _lock = ARKE.try_lock().map_err(|_| Error::Busy)?;
    let mut batch = Search { hits: Vec::new(), more: false };
    let mut folders = Vec::new();
    for root in roots {
        if cancelled.load(Relaxed) {
            return Err(Error::Unavailable);
        }
        match search_request(root, query, kind) {
            Ok(mut req) if check_path(root, true) == Ok(true) => {
                // Filter before the external limit so directories cannot crowd out files.
                if files_only && kind == Kind::All {
                    req["kind"] = "file".into();
                }
                folders.push((root, req));
            }
            Err(Error::UnsupportedQuery) => return Err(Error::UnsupportedQuery),
            _ => batch.more = true,
        }
    }
    if folders.is_empty() {
        return Err(Error::InvalidPath);
    }
    let (mut start, _guard) = verified(Tool::Arke, exe, sha256)?;
    if cancelled.load(Relaxed) {
        return Err(Error::Unavailable);
    }
    check_window(exe)?;
    let mut child = if resident(exe)? { None } else { Some(start.arg("--background").spawn().map_err(|_| Error::Unavailable)?) };
    let start = Instant::now();
    let mut successful = false;
    let mut seen = HashSet::new();
    for (root, req) in folders {
        if start.elapsed() >= Duration::from_secs(5) || batch.hits.len() >= LIMIT {
            batch.more = true;
            break;
        }
        let reply = loop {
            if cancelled.load(Relaxed) {
                return Err(Error::Unavailable);
            }
            if let Some(p) = child.as_mut() {
                if p.try_wait().map_err(|_| Error::Unavailable)?.is_some() {
                    if !resident(exe)? {
                        return Err(Error::Unavailable);
                    }
                } else if !crate::util::process_path(p.id()).is_some_and(|s| s.eq_ignore_ascii_case(exe)) {
                    return Err(Error::Changed);
                }
            }
            if check_path(root, true) != Ok(true) {
                break Err(Error::InvalidPath);
            }
            let result = request_api(local_command(exe)?, req.clone(), Duration::from_secs(4));
            // Another query may have started the resident and then been
            // cancelled before its pipe became ready. Retry that handoff too.
            if matches!(result, Err(Error::Unavailable)) && !successful && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            break result.and_then(|reply| validate_hits(&reply, root, query, kind));
        };
        child = None;
        match reply {
            Ok(result) => {
                successful = true;
                batch.more |= result.more;
                for h in result.hits {
                    if (files_only && h.folder) || !seen.insert(h.path.to_lowercase()) {
                        continue;
                    }
                    if batch.hits.len() == LIMIT {
                        batch.more = true;
                        break;
                    }
                    batch.hits.push(h);
                }
            }
            Err(e) if !successful && e != Error::InvalidPath => return Err(e),
            Err(_) => batch.more = true,
        }
    }
    if successful {
        Ok(batch)
    } else {
        Err(Error::Unavailable)
    }
}

/// Treat every response as untrusted. Match the folder by path components
/// before probing any returned file. Never send an out-of-scope path to Windows.
fn validate_hits(reply: &Value, root: &str, query: &str, kind: Kind) -> Result<Search, Error> {
    let hits = reply["hits"].as_array().ok_or(Error::Failed)?;
    let more = reply["more"].as_bool().ok_or(Error::Failed)?;
    let total = reply.get("total").ok_or(Error::Failed)?;
    if hits.len() > LIMIT || (!total.is_null() && total.as_u64().is_none_or(|n| n < hits.len() as u64 || (!more && n != hits.len() as u64))) {
        return Err(Error::Failed);
    }
    let filter = Query::project(query, root, kind);
    let mut out = Search { hits: Vec::new(), more };
    let mut seen = HashSet::new();
    for raw in hits {
        let path = raw["path"].as_str().ok_or(Error::Failed)?;
        let folder = raw["is_dir"].as_bool().ok_or(Error::Failed)?;
        if !local(path) || !path.starts_with(root) || path.as_bytes().get(root.len()) != Some(&b'\\') {
            continue;
        }
        let Some(name) = Path::new(path).file_name().and_then(|s| s.to_str()) else { continue };
        let hit = Hit { name: name.into(), path: path.into(), folder };
        if filter.score(&hit).is_none() || !seen.insert(path.to_lowercase()) {
            continue;
        }
        if check_path(path, true) == Ok(folder) {
            out.hits.push(hit);
        }
    }
    Ok(out)
}

fn parse_reply(bytes: &[u8], success: bool) -> Result<Value, Error> {
    if bytes.len() > MAX_REPLY {
        return Err(Error::Failed);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Error::Failed)?;
    if value["v"].as_u64() != Some(1) {
        return Err(Error::Failed);
    }
    if value["error"]["code"] == "unavailable" {
        return Err(Error::Unavailable);
    }
    if !success || value.get("error").is_some() {
        return Err(Error::Failed);
    }
    Ok(value)
}

fn request_api(mut cmd: Command, req: Value, budget: Duration) -> Result<Value, Error> {
    let body = serde_json::to_vec(&req).map_err(|_| Error::Failed)?;
    let mut child = cmd.args(["--api", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|_| Error::Failed)?;
    let result = exchange(&mut child, body, budget);
    // Only the short-lived CLI we just spawned, never an existing UI process.
    if result.is_err() && matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn exchange(child: &mut Child, request: Vec<u8>, budget: Duration) -> Result<Value, Error> {
    let start = Instant::now();
    let mut input = child.stdin.take().ok_or(Error::Failed)?;
    let output = child.stdout.take().ok_or(Error::Failed)?;
    // Both pipes may fill. Keep potentially blocking I/O away from the timer;
    // don't wait for EOF after a complete line if a new GUI inherited a pipe.
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("Arke reply".into())
        .spawn(move || {
            let answer = (|| {
                input.write_all(&request)?;
                drop(input);
                let mut line = Vec::new();
                BufReader::new(output).take(MAX_REPLY as u64 + 1).read_until(b'\n', &mut line)?;
                Ok::<_, std::io::Error>(line)
            })();
            let _ = tx.send(answer);
        })
        .map_err(|_| Error::Failed)?;
    let line = match rx.recv_timeout(budget) {
        Ok(Ok(line)) if line.len() <= MAX_REPLY => line,
        Err(mpsc::RecvTimeoutError::Timeout) => return Err(Error::Timeout),
        _ => return Err(Error::Failed),
    };
    loop {
        if let Some(status) = child.try_wait().map_err(|_| Error::Failed)? {
            return parse_reply(&line, status.success());
        }
        if start.elapsed() >= budget {
            return Err(Error::Timeout);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests;
