//! The optional Windows desktop companion is a view. The index and queries stay in Smooth.
//! Private inherited pipes, no TCP listener, global named endpoint or command-line queries.
use serde_json::{json, Value};
use smooth_platform::files;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::time::Instant;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

pub const COMPANION: &str = "Smooth.Search.exe";
pub fn available() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.with_file_name(COMPANION).is_file())
}
#[derive(Default)]
pub struct Search {
    pipe: Option<(u32, Sender<String>)>,
}
impl Search {
    pub fn reply(&self, shortcut: &str, error: &str) {
        if let Some((_, pipe)) = &self.pipe {
            let _ = pipe.send(json!({"saved":shortcut,"error":error}).to_string());
        }
    }
    pub fn show(&mut self, cfg: &smooth_core::config::SearchCfg, edit: bool, link: crate::jobs::Link) -> std::io::Result<()> {
        let show = json!({"show":true,"recent":cfg.recent,"shortcut":cfg.super_shortcut,"edit":edit}).to_string();
        if let Some((pid, pipe)) = &self.pipe {
            let _ = unsafe { AllowSetForegroundWindow(*pid) };
            if pipe.send(show.clone()).is_ok() {
                return Ok(());
            }
        }
        let exe = std::env::current_exe()?.with_file_name(COMPANION);
        let mut child = Command::new(&exe).current_dir(exe.parent().unwrap()).arg("--hosted").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let pid = child.id();
        let _ = unsafe { AllowSetForegroundWindow(pid) };
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = channel::<String>();
        let _ = tx.send(show);
        std::thread::Builder::new().name("search-view".into()).spawn(move || {
            for msg in rx {
                if msg.is_empty() || writeln!(input, "{msg}").is_err() {
                    break;
                }
            }
        })?;
        let results = tx.clone();
        std::thread::Builder::new().name("search-index".into()).spawn(move || {
            let init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(data) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(key) = data["shortcut"].as_str() {
                    link.send(crate::jobs::Msg::FileShortcut(key.to_owned()));
                    continue;
                }
                let Some((seq, q, category, sort, limit)) = params(&data) else { continue };
                let start = Instant::now();
                let (source, hits) = files::super_search(q, category, sort, limit);
                let rows: Vec<_> = hits.iter().map(|h| json!([h.path, h.folder])).collect();
                if results.send(json!({"seq":seq,"source":source,"ms":start.elapsed().as_millis() as u64,"items":rows}).to_string()).is_err() {
                    break;
                }
            }
            let _ = results.send(String::new());
            if init.is_ok() {
                unsafe { RoUninitialize() };
            }
            let _ = child.wait();
        })?;
        self.pipe = Some((pid, tx));
        Ok(())
    }
}

fn params(data: &Value) -> Option<(u64, &str, usize, usize, usize)> {
    let q = data["q"].as_str()?.trim();
    if q.is_empty() || q.len() > 4096 || q.contains('\0') {
        return None;
    }
    Some((data["seq"].as_u64()?, q, data["category"].as_u64()?.min(6) as usize, data["sort"].as_u64()?.min(3) as usize, data["limit"].as_u64()?.clamp(1, 500) as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_requests_preserve_native_syntax() {
        let req = json!({"q":"  ext:xlsx 铜矿  ","seq":2,"category":3,"sort":1,"limit":100000});
        assert_eq!(params(&req), Some((2, "ext:xlsx 铜矿", 3, 1, 500)));
        assert!(params(&json!({"q":"\0"})).is_none());
    }
}
