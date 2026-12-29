//! Share one on-demand PDH query between adapter and program views.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuProcess {
    pub exe: String,
    /// Busiest physical engine for this program across all adapters, 0–1.
    pub load: f32,
}

type Engine = (u64, u32, u32);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub dedicated_total: u64,
    pub shared_total: u64,
    pub dedicated: Option<u64>,
    pub shared: Option<u64>,
    /// Busiest physical engine across all processes on this adapter.
    pub load: Option<f32>,
}

#[derive(Default)]
pub(super) struct Monitor {
    adapters: Vec<(u64, Gpu)>,
    counters: Option<Counters>,
    created: Option<Instant>,
    last: Option<(Instant, u64)>,
}

impl Monitor {
    pub(super) fn sample(&mut self, programs: bool) -> (Vec<Gpu>, Option<Vec<GpuProcess>>) {
        if self.created.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            self.adapters = adapters();
            if self.counters.is_none() {
                self.counters = Counters::start();
            }
            self.created = Some(Instant::now());
        }
        let mut gpus = self.adapters.clone();
        let mut top = None;
        if let Some(c) = &self.counters {
            let before = super::ft(unsafe { GetSystemTimeAsFileTime() });
            if unsafe { PdhCollectQueryData(c.query) } == 0 {
                let previous = self.last.replace((Instant::now(), before));
                let mut loads: HashMap<Engine, f64> = HashMap::new();
                if let Some((_, start)) = previous.filter(|(at, _)| at.elapsed() < Duration::from_secs(5)) {
                    let mut rows = Vec::new();
                    for (name, value) in values(c.engine) {
                        if let Some(key) = engine(&name) {
                            *loads.entry(key).or_default() += value;
                            if programs {
                                if let Some(pid) = name.strip_prefix("pid_").and_then(|s| s.split('_').next()?.parse().ok()) {
                                    rows.push((pid, key, value));
                                }
                            }
                        }
                    }
                    if !rows.is_empty() {
                        top = rank(rows, start, super::identity);
                    }
                }
                let dedicated = memory(c.dedicated);
                let shared = memory(c.shared);
                for (id, gpu) in &mut gpus {
                    gpu.dedicated = dedicated.get(id).copied();
                    gpu.shared = shared.get(id).copied();
                    gpu.load = peak(&loads, *id);
                }
            } else {
                self.last = None;
            }
        }
        (gpus.into_iter().map(|(_, gpu)| gpu).collect(), top)
    }
}

fn rank(rows: Vec<(u32, Engine, f64)>, start: u64, mut identify: impl FnMut(u32) -> Option<(String, u64)>) -> Option<Vec<GpuProcess>> {
    let mut names = HashMap::new();
    let mut usage = HashMap::<&str, HashMap<Engine, f64>>::new();
    // Only resolve active PIDs. Don't attribute a PDH delta to a process born during it.
    for &(pid, _, value) in &rows {
        if value > 0.0 {
            names.entry(pid).or_insert_with(|| identify(pid).filter(|(_, created)| *created <= start));
        }
    }
    for (pid, key, value) in rows {
        if let Some(Some((exe, _))) = names.get(&pid) {
            *usage.entry(exe).or_default().entry(key).or_default() += value;
        }
    }
    if usage.is_empty() && !names.is_empty() {
        return None;
    }
    let mut output: Vec<_> = usage
        .into_iter()
        .map(|(exe, engines)| {
            let load = (engines.into_values().fold(0.0, f64::max) * 0.01).clamp(0.0, 1.0) as f32;
            GpuProcess { exe: exe.to_owned(), load }
        })
        .collect();
    output.sort_by(|a, b| b.load.total_cmp(&a.load).then(a.exe.cmp(&b.exe)));
    output.truncate(5);
    Some(output)
}
fn peak(loads: &HashMap<(u64, u32, u32), f64>, id: u64) -> Option<f32> {
    loads.iter().filter(|((key, _, _), _)| *key == id).map(|(_, v)| (v * 0.01).clamp(0.0, 1.0) as f32).max_by(f32::total_cmp)
}
fn luid(name: &str) -> Option<u64> {
    let (_, tail) = name.split_once("luid_")?;
    let mut fields = tail.split('_');
    let hi = u32::from_str_radix(fields.next()?.strip_prefix("0x")?, 16).ok()?;
    let lo = u32::from_str_radix(fields.next()?.strip_prefix("0x")?, 16).ok()?;
    Some((u64::from(hi) << 32) | u64::from(lo))
}
fn engine(name: &str) -> Option<(u64, u32, u32)> {
    let part = |id: &str| name.split_once(id)?.1.split('_').next()?.parse::<u32>().ok();
    Some((luid(name)?, part("_phys_")?, part("_eng_")?))
}
fn memory(counter: PDH_HCOUNTER) -> HashMap<u64, u64> {
    let mut data: HashMap<u64, u64> = HashMap::new();
    for (name, v) in values(counter) {
        if let Some(id) = luid(&name) {
            let slot = data.entry(id).or_default();
            *slot = slot.saturating_add(v as u64);
        }
    }
    data
}
fn adapters() -> Vec<(u64, Gpu)> {
    let mut devices = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return devices };
        for i in 0..64 {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(d) = adapter.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let id = ((d.AdapterLuid.HighPart as u64) << 32) | d.AdapterLuid.LowPart as u64;
            devices.push((id, Gpu { name: crate::util::text(&d.Description), dedicated_total: d.DedicatedVideoMemory as u64, shared_total: d.SharedSystemMemory as u64, ..Gpu::default() }));
        }
    }
    devices
}

struct Counters {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    dedicated: PDH_HCOUNTER,
    shared: PDH_HCOUNTER,
}
impl Counters {
    fn start() -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let counter = |name: PCWSTR| {
                let mut h = PDH_HCOUNTER::default();
                if PdhAddEnglishCounterW(query, name, 0, &mut h) != 0 {
                    PDH_HCOUNTER::default()
                } else {
                    h
                }
            };
            Some(Self {
                query,
                engine: counter(w!(r"\GPU Engine(*)\Utilization Percentage")),
                dedicated: counter(w!(r"\GPU Adapter Memory(*)\Dedicated Usage")),
                shared: counter(w!(r"\GPU Adapter Memory(*)\Shared Usage")),
            })
        }
    }
}
impl Drop for Counters {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    if counter.is_invalid() {
        return Vec::new();
    }
    let (mut bytes, mut count) = (0, 0);
    unsafe {
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None) != PDH_MORE_DATA || bytes == 0 || bytes > 8 * 1024 * 1024 {
            return Vec::new();
        }
        // PDH writes a typed array followed by variable-length UTF-16 names into this one buffer.
        let mut data = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())];
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(data.as_mut_ptr())) != 0 || count as usize > data.len() {
            return Vec::new();
        }
        let base = data.as_ptr() as usize;
        let end = base + std::mem::size_of_val(data.as_slice());
        data[..count as usize]
            .iter()
            .filter_map(|row| {
                let ptr = row.szName.as_ptr() as usize;
                if !matches!(row.FmtValue.CStatus, PDH_CSTATUS_NEW_DATA | PDH_CSTATUS_VALID_DATA) || ptr < base || ptr >= end || ptr % 2 != 0 {
                    return None;
                }
                let value = row.FmtValue.Anonymous.doubleValue;
                if !value.is_finite() || value < 0.0 {
                    return None;
                }
                let text = std::slice::from_raw_parts(row.szName.as_ptr(), ((end - ptr) / 2).min(1024));
                let name = String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0)?]);
                Some((name, value))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_by_adapter_and_engine_never_add_independent_engines() {
        let a = "pid_17_luid_0x00000000_0x00120034_phys_0_eng_2_engtype_3D";
        let b = "pid_42_luid_0x00000000_0x00120034_phys_0_eng_2_engtype_3D";
        assert_eq!(engine(a), Some((0x120034, 0, 2)));
        assert_eq!(engine(a), engine(b));
        assert!(engine("unknown").is_none());
        assert_eq!(luid("luid_0xFFFFFFFF_0x10000001_phys_0"), Some(0xffffffff10000001));
        let loads = HashMap::from([((1, 0, 1), 40.0), ((1, 0, 2), 70.0), ((2, 0, 2), 190.0)]);
        assert_eq!(peak(&loads, 1), Some(0.7));
        assert_eq!(peak(&loads, 2), Some(1.0));
        assert_eq!(peak(&loads, 3), None);
    }
    #[test]
    fn programs_sum_the_same_engine_but_use_the_busiest_of_distinct_engines() {
        let rows = vec![(1, (0, 0, 1), 40.), (2, (0, 0, 1), 30.), (2, (0, 0, 2), 60.), (3, (1, 0, 1), 120.), (4, (1, 0, 1), 99.)];
        let ranked = rank(rows, 50, |pid| match pid {
            1 | 2 => Some(("editor".to_owned(), 10)),
            3 => Some(("renderer".to_owned(), 20)),
            4 => Some(("reused PID".to_owned(), 51)),
            _ => None,
        })
        .unwrap();
        assert_eq!(ranked, [GpuProcess { exe: "renderer".into(), load: 1.0 }, GpuProcess { exe: "editor".into(), load: 0.7 }]);
        assert!(rank(vec![(1, (1, 0, 0), 0.0)], 10, |_| panic!("idle")).unwrap().is_empty());
        assert!(rank(vec![(1, (1, 0, 0), 1.0)], 10, |_| None).is_none());
        let many = (1..=10).map(|i| (i, (1, 0, 1), i as f64)).collect();
        let ranked = rank(many, 100, |pid| Some((pid.to_string(), 50))).unwrap();
        assert_eq!(ranked.len(), 5);
        assert_eq!((ranked[0].load, ranked[4].load), (0.10, 0.06));
    }
    #[test]
    fn real_adapter_counters_are_optional_and_bounded() {
        let mut monitor = Monitor::default();
        let _ = monitor.sample(false);
        std::thread::sleep(Duration::from_millis(250));
        let (rows, _) = monitor.sample(false);
        eprintln!("adapters={}, utilization={}, memory={}", rows.len(), rows.iter().filter(|g| g.load.is_some()).count(), rows.iter().filter(|g| g.dedicated.is_some()).count());
        assert!(rows.iter().all(|gpu| gpu.load.is_none_or(|v| (0.0..=1.0).contains(&v))));
    }
}
