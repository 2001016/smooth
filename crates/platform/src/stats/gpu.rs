//! On-demand, process-agnostic GPU counters. No extra service or vendor library.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Performance::*;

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
    last: Option<Instant>,
}

impl Monitor {
    pub(super) fn sample(&mut self) -> Vec<Gpu> {
        if self.created.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            self.adapters = adapters();
            if self.counters.is_none() {
                self.counters = Counters::start();
            }
            self.created = Some(Instant::now());
        }
        let mut gpus = self.adapters.clone();
        if let Some(c) = &self.counters {
            if unsafe { PdhCollectQueryData(c.query) } == 0 {
                let previous = self.last.replace(Instant::now()).is_some_and(|t| t.elapsed() < Duration::from_secs(5));
                let mut loads: HashMap<(u64, u32, u32), f64> = HashMap::new();
                if previous {
                    for (name, value) in values(c.engine) {
                        if let Some(key) = engine(&name) {
                            *loads.entry(key).or_default() += value;
                        }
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
        gpus.into_iter().map(|(_, gpu)| gpu).collect()
    }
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
    fn real_adapter_counters_are_optional_and_bounded() {
        let mut monitor = Monitor::default();
        let _ = monitor.sample();
        std::thread::sleep(Duration::from_millis(250));
        let rows = monitor.sample();
        eprintln!("adapters={}, utilization={}, memory={}", rows.len(), rows.iter().filter(|g| g.load.is_some()).count(), rows.iter().filter(|g| g.dedicated.is_some()).count());
        assert!(rows.iter().all(|gpu| gpu.load.is_none_or(|v| (0.0..=1.0).contains(&v))));
    }
}
