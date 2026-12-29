//! One minute of on-screen samples. The bar and the panel can sample at different rates.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const WINDOW: u64 = 60;
const GAP: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, PartialEq)]
pub enum Metric {
    Cpu,
    Memory,
    Down,
    Up,
}

struct Reading {
    at: Instant,
    values: [f32; 4],
    baseline: bool,
}

#[derive(Default)]
pub struct History {
    readings: VecDeque<Reading>,
}

impl History {
    pub fn warming_up(&self) -> bool {
        self.readings.len() < 2
    }

    /// The first pair of CPU and network counters after a pause is only a baseline.
    /// Keep a hard bound as well as a time window in case many requests arrive together.
    pub fn push(&mut self, at: Instant, cpu: f32, memory: f32, down: f32, up: f32) {
        if let Some(last) = self.readings.back() {
            if at <= last.at {
                return;
            }
            if at - last.at > GAP {
                self.readings.clear();
            }
        }
        while self.readings.len() >= 256 || self.readings.front().is_some_and(|r| at - r.at > Duration::from_secs(WINDOW)) {
            self.readings.pop_front();
        }
        let values = [cpu.clamp(0.0, 1.0), memory.clamp(0.0, 1.0), down, up];
        self.readings.push_back(Reading { at, values, baseline: self.readings.is_empty() });
    }

    /// X is the normalized time within the past minute. No zero padding while warming up.
    pub fn series(&self, metric: Metric) -> Vec<(f32, f32)> {
        let Some(latest) = self.readings.back() else { return vec![] };
        self.readings
            .iter()
            .filter(|r| !r.baseline || metric == Metric::Memory)
            .map(|r| {
                let age = latest.at - r.at;
                (1.0 - age.as_secs_f32() / WINDOW as f32, r.values[metric as usize])
            })
            .collect()
    }
}

/// Alerts are edge-triggered after ten continuous seconds. Suppressed notifications
/// and gaps do not carry into a new session. Cooldown is global across all drives.
#[derive(Default)]
pub struct LoadAlerts {
    last: Option<Instant>,
    since: std::collections::BTreeMap<Resource, Instant>,
    alerted: std::collections::BTreeSet<Resource>,
    cooldown: Option<Instant>,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Resource {
    Cpu,
    Memory,
    Disk(u32),
}
impl LoadAlerts {
    pub fn pause(&mut self) {
        self.since.clear();
        self.alerted.clear();
        self.last = None;
    }
    pub fn check(&mut self, at: Instant, threshold: u8, levels: impl IntoIterator<Item = (Resource, f32)>) -> Option<(Resource, u8)> {
        if self.last.is_some_and(|last| at <= last) {
            return None;
        }
        if self.last.is_some_and(|last| at - last > GAP) {
            self.pause();
        }
        self.last = Some(at);
        let cutoff = f32::from(threshold) / 100.;
        let mut fresh = std::collections::BTreeSet::new();
        let mut candidate = None;
        for (key, value) in levels {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) || !fresh.insert(key) {
                continue;
            }
            if value < cutoff {
                self.since.remove(&key);
                if value < cutoff - 0.05 {
                    self.alerted.remove(&key);
                }
                continue;
            }
            let since = self.since.entry(key).or_insert(at);
            if at - *since >= Duration::from_secs(10) && !self.alerted.contains(&key) {
                let level = (value * 100.).round() as u8;
                if candidate.is_none_or(|(_, high)| level > high) {
                    candidate = Some((key, level));
                }
            }
        }
        self.since.retain(|key, _| fresh.contains(key));
        self.alerted.retain(|key| fresh.contains(key));
        if self.cooldown.is_some_and(|end| at < end) {
            return None;
        }
        let (key, level) = candidate?;
        self.alerted.insert(key);
        self.cooldown = Some(at + Duration::from_secs(120));
        Some((key, level))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_alert_on_spikes_gaps_or_hidden_intervals() {
        let mut alarm = LoadAlerts::default();
        let base = Instant::now();
        for t in [0, 2, 4, 6, 8, 20, 22, 24] {
            assert!(alarm.check(base + Duration::from_secs(t), 90, [(Resource::Cpu, 0.97)]).is_none());
        }
        alarm.pause();
        for t in 25..35 {
            assert!(alarm.check(base + Duration::from_secs(t), 90, [(Resource::Cpu, 0.97)]).is_none());
        }
        assert_eq!(alarm.check(base + Duration::from_secs(35), 90, [(Resource::Cpu, 0.97)]), Some((Resource::Cpu, 97)));
    }
    #[test]
    fn thresholds_cooldown_hysteresis_and_distinct_drives() {
        let mut alarm = LoadAlerts::default();
        let base = Instant::now();
        let mut alerts = vec![];
        for second in 0..=270 {
            let disk = Resource::Disk(if second < 6 { 0 } else { 1 });
            if let Some(hit) = alarm.check(base + Duration::from_secs(second), 90, [(Resource::Memory, if second == 200 { 0.75 } else { 0.94 }), (disk, 0.99), (Resource::Cpu, 0.88)]) {
                alerts.push((second, hit));
            }
        }
        assert_eq!(alerts, vec![(10, (Resource::Memory, 94)), (130, (Resource::Disk(1), 99)), (250, (Resource::Memory, 94))]);
    }
    #[test]
    fn time_not_sample_count_determines_the_axis() {
        let mut h = History::default();
        let t = Instant::now();
        h.push(t, 0.0, 0.5, 0.0, 0.0);
        assert!(h.warming_up() && h.series(Metric::Cpu).is_empty());
        assert_eq!(h.series(Metric::Memory), vec![(1.0, 0.5)]);
        h.push(t + Duration::from_secs(2), 0.3, 0.6, 1.0, 2.0);
        h.push(t + Duration::from_secs(3), 0.8, 0.7, 3.0, 4.0);
        assert!(!h.warming_up());
        let v = h.series(Metric::Memory);
        assert_eq!(v[0], (1.0 - 3.0 / 60.0, 0.5));
        assert_eq!(v[1], (1.0 - 1.0 / 60.0, 0.6));
        assert_eq!(v[2], (1.0, 0.7));
        assert_eq!(h.series(Metric::Up)[1].1, 4.0);
        assert_eq!(h.series(Metric::Down)[1].1, 3.0);
    }

    #[test]
    fn expire_peaks_and_restart_without_drawing_over_an_idle_interval() {
        let mut h = History::default();
        let t = Instant::now();
        for k in 0..=62 {
            h.push(t + Duration::from_secs(k), if k == 1 { 0.9 } else { 0.2 }, 0.6, 3.0, 1.0);
        }
        let v = h.series(Metric::Cpu);
        assert_eq!(v.len(), 61);
        assert_eq!(v[0], (0.0, 0.2));
        assert!(v.iter().all(|p| p.1 == 0.2));
        h.push(t + Duration::from_secs(80), 0.9, 0.7, 9.0, 5.0);
        h.push(t, 0.9, 0.1, 9.0, 5.0);
        assert!(h.series(Metric::Cpu).is_empty() && h.series(Metric::Up).is_empty());
        assert_eq!(h.series(Metric::Memory), vec![(1.0, 0.7)]);
    }
}
