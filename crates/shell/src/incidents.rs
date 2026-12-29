//! A single record per sustained load episode, independent of notification cooldowns.
//! Only short process names are retained. All I/O runs on the sampling worker.
use serde_json::{json, Value};
use smooth_core::performance::Resource;
use smooth_platform::{
    files::local,
    stats::{Process, Stats},
    util,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DAY: i64 = 86400;
const MAX: usize = 1024;
const GAP: Duration = Duration::from_secs(4);

#[derive(Clone)]
pub struct Incident {
    pub time: String,
    pub resource: Resource,
    pub peak: u8,
    pub process: Option<String>,
    utc: i64,
}
fn time(utc: i64) -> String {
    let seconds = util::to_local(utc).rem_euclid(DAY);
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}
#[derive(Default, Clone)]
pub struct Incidents(VecDeque<Incident>);
impl Incidents {
    pub fn recent(&self, hours: u8) -> Vec<&Incident> {
        let utc = util::now();
        let start = utc - 3600 * i64::from(hours.min(24));
        self.0.iter().rev().filter(|r| (start..=utc).contains(&r.utc)).collect()
    }
    fn bytes(&self) -> Vec<u8> {
        let items: Vec<_> = self
            .0
            .iter()
            .map(|r| {
                let kind = match r.resource {
                    Resource::Cpu => -1,
                    Resource::Memory => -2,
                    Resource::Disk(n) => i64::from(n),
                };
                json!([r.utc, kind, r.peak, r.process])
            })
            .collect();
        json!({"load_v1":items}).to_string().into_bytes()
    }
    fn decode(bytes: &[u8], now: i64) -> Option<Self> {
        let raw: Value = serde_json::from_slice(bytes).ok()?;
        let items = raw["load_v1"].as_array()?;
        let mut log = Self::default();
        for item in items.iter().rev().take(MAX) {
            let Some(utc) = item[0].as_i64().filter(|u| (now - DAY..=now).contains(u)) else { continue };
            let resource = match item[1].as_i64() {
                Some(-1) => Resource::Cpu,
                Some(-2) => Resource::Memory,
                Some(n @ 0..=4294967295) => Resource::Disk(n as u32),
                _ => continue,
            };
            let Some(peak) = item[2].as_u64().filter(|p| *p <= 100) else { continue };
            let process = item[3].as_str().and_then(short_name);
            log.0.push_front(Incident { time: time(utc), resource, peak: peak as u8, process, utc });
        }
        Some(log)
    }
}

fn short_name(path: &str) -> Option<String> {
    let s = Path::new(path).file_name()?.to_str()?;
    (!s.is_empty() && !s.contains(':') && !s.chars().any(char::is_control)).then(|| s.chars().take(96).collect())
}

pub fn leader(resource: Resource, rows: &[Process]) -> Option<String> {
    let leader = match resource {
        Resource::Cpu => rows.iter().filter(|p| p.cpu.is_finite() && p.cpu > 0.).max_by(|a, b| a.cpu.total_cmp(&b.cpu)),
        Resource::Memory => rows.iter().filter(|p| p.memory > 0).max_by_key(|p| p.memory),
        Resource::Disk(_) => None,
    };
    leader.and_then(|p| short_name(&p.exe))
}
struct Run {
    since: Instant,
    peak: u8,
    process: Option<String>,
    reported: Option<i64>,
}
#[derive(Default)]
pub struct Recorder {
    pub log: Incidents,
    runs: BTreeMap<Resource, Run>,
    last: Option<Instant>,
    cutoff: Option<u8>,
}
impl Recorder {
    fn path() -> PathBuf {
        util::data_dir().join("load-history.bin")
    }
    pub fn load() -> Self {
        let Some(bytes) = local::load_diagnostics(&Self::path()) else { return Self::default() };
        let Some(log) = Incidents::decode(&bytes, util::now()) else { return Self::default() };
        let recorder = Self { log, ..Default::default() };
        if recorder.log.bytes() != bytes {
            recorder.save();
        }
        recorder
    }
    pub fn save(&self) {
        let _ = local::save_diagnostics(&Self::path(), &self.log.bytes());
    }
    pub fn observe(&mut self, at: Instant, utc: i64, threshold: Option<u8>, stats: &Stats, rows: &[Process]) -> bool {
        if self.last.is_some_and(|last| at <= last) {
            return false;
        }
        if self.cutoff != threshold || self.last.is_some_and(|last| at - last > GAP) {
            self.runs.clear();
        }
        self.cutoff = threshold;
        self.last = Some(at);
        let old = self.log.0.len();
        self.log.0.retain(|r| (utc - DAY..=utc).contains(&r.utc));
        let mut changed = old != self.log.0.len();
        let Some(limit) = threshold else { return changed };
        let mut levels = BTreeMap::new();
        levels.insert(Resource::Cpu, stats.cpu);
        levels.insert(Resource::Memory, stats.mem_used as f32 / stats.mem_total.max(1) as f32);
        for disk in &stats.disks {
            if let (Some(n), Some(_)) = (disk.drive, &disk.io) {
                levels.insert(Resource::Disk(n), disk.busy);
            }
        }
        levels.retain(|_, v| (f32::from(limit) / 100. ..=1.).contains(v));
        self.runs.retain(|k, _| levels.contains_key(k));
        for (resource, level) in levels {
            let run = self.runs.entry(resource).or_insert(Run { since: at, peak: 0, process: None, reported: None });
            let peak = (level * 100.).round() as u8;
            let higher = peak > run.peak;
            let retry = run.process.is_none() && !matches!(resource, Resource::Disk(_));
            if higher || retry {
                run.peak = run.peak.max(peak);
                run.process = leader(resource, rows);
            }
            if at - run.since < Duration::from_secs(10) {
                continue;
            }
            if let Some(old) = run.reported {
                if !higher && !(retry && run.process.is_some()) && (old..old + 60).contains(&utc) {
                    continue;
                }
                if let Some(i) = self.log.0.iter().rposition(|e| e.resource == resource && e.utc == old) {
                    self.log.0.remove(i);
                }
            }
            run.reported = Some(utc);
            self.log.0.push_back(Incident { time: time(utc), utc, resource, peak: run.peak, process: run.process.clone() });
            if self.log.0.len() > MAX {
                self.log.0.pop_front();
            }
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simultaneous_peaks_are_deduplicated_and_names_have_no_path() {
        let mut r = Recorder::default();
        let start = Instant::now();
        let utc = util::now() - 200;
        let mut s = Stats { cpu: 0.93, mem_used: 95, mem_total: 100, ..Default::default() };
        let rows = [Process { exe: r"C:\Private\cpu.exe".into(), cpu: 0.65, memory: 1 }, Process { exe: r"C:\Private\mem.exe".into(), cpu: 0.01, memory: 50 }];
        for t in (0..=14).step_by(2) {
            if t == 12 {
                s.cpu = 0.99;
            }
            let changed = r.observe(start + Duration::from_secs(t), utc + t as i64, Some(90), &s, &rows);
            assert_eq!(changed, matches!(t, 10 | 12));
        }
        let events = r.log.recent(1);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].peak, 99);
        assert_eq!(events[0].process.as_deref(), Some("cpu.exe"));
        assert_eq!(events[1].process.as_deref(), Some("mem.exe"));
        assert!(!String::from_utf8_lossy(&r.log.bytes()).contains("Private"));
        r.observe(start + Duration::from_secs(16), utc + 16, None, &s, &rows);
        assert!(r.runs.is_empty());
    }
    #[test]
    fn gap_restarts_the_ten_second_timer() {
        let mut r = Recorder::default();
        let start = Instant::now();
        for t in [0, 2, 4, 6, 8, 14, 16, 18, 20, 22, 24] {
            let s = Stats { cpu: 1., ..Default::default() };
            assert_eq!(r.observe(start + Duration::from_secs(t), 100 + t as i64, Some(90), &s, &[]), t == 24);
        }
    }
    #[test]
    fn bounded_history_survives_account_storage_and_ignores_invalid_rows() {
        let utc = util::now();
        let data = json!({"load_v1":[[utc-86401,-1,91,null],[utc-8000,2,97,null],[utc-50,-2,94,"worker.exe"],[utc+500,-1,90,null],[utc,-3,99,null],[utc,-1,105,null],false]});
        let log = Incidents::decode(data.to_string().as_bytes(), utc).unwrap();
        let p = std::env::temp_dir().join(format!("smooth-load-{}.bin", std::process::id()));
        local::save_diagnostics(&p, &log.bytes()).unwrap();
        assert!(!String::from_utf8_lossy(&std::fs::read(&p).unwrap()).contains("worker.exe"));
        let decoded = Incidents::decode(&local::load_diagnostics(&p).unwrap(), utc).unwrap();
        std::fs::remove_file(p).unwrap();
        assert_eq!(decoded.recent(1).len(), 1);
        assert_eq!(decoded.recent(24).len(), 2);
        assert_eq!(decoded.recent(24)[1].resource, Resource::Disk(2));
        assert!(Incidents::decode(b"garbage", utc).is_none());
    }
}
