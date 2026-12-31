//! One worker per real shell. Only control an Argus instance we spawned.
use super::{ARGUS, Tool, resident_tool, verified};
use smooth_core::config::SearchCfg;
use std::io::Write;
use std::process::{Child, Stdio};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

static STATUS: AtomicU8 = AtomicU8::new(0);
pub fn running() -> bool {
    STATUS.load(Ordering::Relaxed) == 1
}
pub fn status() -> &'static str {
    match STATUS.load(Ordering::Relaxed) {
        1 => "Argus 运行中",
        2 => "Argus 等待恢复",
        3 => "Argus 请检查绑定",
        4 => "Argus 已退出",
        _ => "Argus",
    }
}
fn crashed(code: Option<i32>) -> bool {
    matches!(code, Some(101)) || code.is_some_and(|x| (x as u32) >= 0xc0000000 && x as u32 != 0xc000013a)
}
#[derive(PartialEq, Clone)]
struct Policy {
    argus: smooth_core::config::LocalTool,
    on: bool,
    recover: bool,
    stop: bool,
}
impl From<&SearchCfg> for Policy {
    fn from(s: &SearchCfg) -> Self {
        Self { argus: s.argus.clone(), on: s.follow_argus, recover: s.recover_argus, stop: s.stop_argus }
    }
}
pub struct Worker(Option<mpsc::Sender<Policy>>, Option<std::thread::JoinHandle<()>>);
impl Worker {
    pub fn new(s: &SearchCfg, trial: bool) -> Self {
        if trial {
            return Self(None, None);
        }
        let policy = Policy::from(s);
        let arke = (s.auto_arke && s.arke.configured()).then(|| s.arke.clone());
        let (tx, rx) = mpsc::channel();
        let task = std::thread::Builder::new()
            .name("local tools".into())
            .spawn(move || {
                if let Some(t) = arke {
                    if matches!(super::resident(&t.path), Ok(false)) {
                        if let Ok((mut cmd, _file)) = verified(Tool::Arke, &t.path, &t.sha256) {
                            let _ = cmd.arg("--background").spawn();
                        }
                    }
                }
                monitor(policy, rx);
            })
            .ok();
        Self(Some(tx), task)
    }
    pub fn update(&self, s: &SearchCfg) {
        if let Some(tx) = &self.0 {
            let _ = tx.send(s.into());
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.0.take();
        if let Some(t) = self.1.take() {
            let _ = t.join();
        }
    }
}
fn monitor(mut p: Policy, rx: mpsc::Receiver<Policy>) {
    let mut child: Option<Child> = None;
    let mut due = p.on.then(Instant::now);
    let mut retries = 0u8;
    let mut poll = Instant::now();
    loop {
        if let Some(c) = &mut child {
            if let Ok(Some(exit)) = c.try_wait() {
                child = None;
                STATUS.store(4, Ordering::Relaxed);
                if p.on && p.recover && crashed(exit.code()) && retries < 3 {
                    retries += 1;
                    due = Some(Instant::now() + Duration::from_secs(2u64.pow(retries.into())));
                    STATUS.store(2, Ordering::Relaxed);
                }
            }
        }
        if child.is_none() && p.argus.configured() && (poll <= Instant::now() || due.is_some_and(|d| d <= Instant::now())) {
            poll = Instant::now() + Duration::from_secs(15);
            let launch = p.on && due.is_some_and(|d| d <= Instant::now());
            if let Ok(_lock) = ARGUS.try_lock() {
                let t = &p.argus;
                let state = match resident_tool(&t.path, "argus.exe") {
                    Ok(true) => {
                        due = None;
                        1
                    }
                    Ok(false) if launch => {
                        due = None;
                        match verified(Tool::Argus, &t.path, &t.sha256)
                            .and_then(|(mut cmd, _pin)| cmd.args(["--hidden", "--control-stdin"]).stdin(Stdio::piped()).spawn().map_err(|_| super::Error::Failed))
                        {
                            Ok(c) => {
                                child = Some(c);
                                1
                            }
                            Err(_) => 3,
                        }
                    }
                    Ok(false) if due.is_some() && p.on => 2,
                    Ok(false) => 4,
                    Err(_) => {
                        due = None;
                        3
                    }
                };
                STATUS.store(state, Ordering::Relaxed);
            }
        }
        match rx.recv_timeout(Duration::from_secs(if child.is_some() || due.is_some() && p.on && p.argus.configured() { 1 } else { 15 })) {
            Ok(next) => {
                if next.argus != p.argus {
                    child = None;
                    STATUS.store(0, Ordering::Relaxed);
                }
                if next.argus != p.argus || next.on != p.on {
                    retries = 0;
                    due = (next.on && child.is_none()).then(Instant::now);
                }
                if !next.recover && retries > 0 {
                    due = None;
                }
                poll = Instant::now();
                p = next;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if p.stop {
                    if let Some(input) = child.as_mut().and_then(|c| c.stdin.as_mut()) {
                        let _ = input.write_all(b"{\"exit\":true}\n");
                    }
                }
                break;
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_exit_wins() {
        for code in [0, 1, 0xc000013au32 as i32] {
            assert!(!crashed(Some(code)));
        }
        assert!(crashed(Some(101)));
        assert!(crashed(Some(0xc0000005u32 as i32)));
    }
}
