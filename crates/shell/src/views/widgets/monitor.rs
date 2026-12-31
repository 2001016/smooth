//! A shared frame for live performance, load incidents and Argus shortcuts.
//! Only the middle scrolls. The time range and the external actions stay reachable.
use super::{disk_card, gpu_card, load_chart, load_color, network_chart, percent, share, speed, PAD};
use crate::state::{Act, ArgusPage, IconRef, State, What};
use crate::ui::{bytes, g, Ctx, Kind, Role, Ui};
use smooth_core::config::Island;
use smooth_core::i18n::tr;
use smooth_core::performance::{Metric, Resource};
use smooth_core::{rect, Rect};

const WIDTH: f32 = 488.;
const TABS: f32 = 38.;
const WINDOW: f32 = 42.;
const ARGUS: f32 = 68.;
const TOP: usize = 5;
const PROCESS_ROW: f32 = 34.;
const RANKING: f32 = 34. + TOP as f32 * PROCESS_ROW;
const LOAD: f32 = 124.;
const NETWORK: f32 = 234.;
const GPU_ROW: f32 = 148.;
const DISK_ROW: f32 = 150.;
const DISK_FOOTER: f32 = 34.;
const EVENT_ROW: f32 = 38.;

fn live_height(st: &State, metric: Island) -> f32 {
    match metric {
        Island::Memory | Island::Cpu => LOAD + 10. + RANKING,
        Island::Network => NETWORK + 10. + RANKING + DISK_FOOTER,
        Island::Gpu => GPU_ROW * st.stats.gpus.len().max(1) as f32 + RANKING,
        Island::Disk => DISK_ROW * st.stats.disks.len().max(1) as f32 + DISK_FOOTER,
        _ => unreachable!(),
    }
}

pub(super) fn size(st: &State, ctx: Ctx, metric: Island) -> (f32, f32) {
    let footer = if st.cfg.search.argus.configured() { ARGUS } else { 0. };
    let floor = if st.load_window == 0 { 0. } else { 336. };
    let h = PAD * 2. + TABS + WINDOW + live_height(st, metric).clamp(floor, 502.) + footer;
    (WIDTH.min(ctx.w - 24.), h.min(ctx.h - 90.))
}

// Equal extra padding keeps short and long translated labels on a single row.
fn buttons<const N: usize>(ui: &Ui, mut row: Rect, labels: [&str; N]) -> [Rect; N] {
    let widths = labels.map(|s| ui.p.measure(s, 13., 600) + 18.);
    let rest = (row.w - 4. * (N - 1) as f32 - widths.iter().sum::<f32>()) / N as f32;
    widths.map(|w| {
        let button = row.cut_left((w + rest).max(0.));
        row.cut_left(4.);
        button
    })
}

fn tabs(ui: &mut Ui, a: &mut Rect, current: Island) {
    let window = ui.st.load_window;
    let items = [(Island::Cpu, "CPU"), (Island::Memory, tr("Memory")), (Island::Network, tr("Network")), (Island::Gpu, "GPU"), (Island::Disk, tr("Disks"))];
    let cells = buttons(ui, a.cut_top(TABS).cut_top(30.), items.map(|(_, name)| name));
    for ((metric, label), cell) in items.into_iter().zip(cells) {
        let on = metric == current && window == 0;
        let act = if on {
            Act::None
        } else if metric == current {
            Act::LoadWindow(0)
        } else {
            Act::Open(What::Widget(metric))
        };
        ui.button(cell, None, label, if on { Kind::Primary } else { Kind::Quiet }, act).role = Role::Radio(on);
    }

    let mut row = a.cut_top(WINDOW).cut_top(30.);
    let c = ui.c;
    ui.p.icon(g::CLOCK, row.cut_left(20.), 14., c.dim);
    row.cut_left(5.);
    let controls = row.cut_right(274.0_f32.min(row.w * 0.68));
    ui.text(tr("Load history"), row, 13., 600, c.text);
    let labels = [tr("Live"), tr("Last hour"), tr("Last 24 h")];
    for ((hours, label), cell) in [0, 1, 24].into_iter().zip(labels).zip(buttons(ui, controls, labels)) {
        let on = window == hours;
        let kind = if !on {
            Kind::Quiet
        } else if hours == 0 {
            Kind::Normal
        } else {
            Kind::Primary
        };
        ui.button(cell, None, label, kind, if on { Act::None } else { Act::LoadWindow(hours) }).role = Role::Radio(on);
    }
}

fn shortcuts(ui: &mut Ui, mut r: Rect) {
    let c = ui.c;
    r.cut_top(8.);
    let mut title = r.cut_top(22.);
    ui.p.icon(g::SPEED, title.cut_left(20.), 14., c.accent);
    title.cut_left(4.);
    ui.text(smooth_platform::bridge::follow::status(), title.cut_left(136.), 13., 600, c.text);
    ui.p.fill(rect(title.x, title.cy(), title.w, 1.), 0., c.track);
    let labels = [tr("Performance details"), tr("Processes"), tr("Startup"), tr("Services"), tr("Network")];
    let pages = [ArgusPage::Performance, ArgusPage::Processes, ArgusPage::Startup, ArgusPage::Services, ArgusPage::Network];
    for ((page, label), cell) in pages.into_iter().zip(labels).zip(buttons(ui, r.cut_bottom(32.), labels)) {
        let spot = ui.button(cell, None, label, Kind::Normal, Act::ArgusPage(page));
        spot.label = format!("Argus · {label}");
        spot.tip = Some(format!("{} · {}", spot.label, page.shortcut()));
    }
}

pub(super) fn draw(ui: &mut Ui, mut a: Rect, metric: Island) {
    let st = ui.st;
    tabs(ui, &mut a, metric);
    if st.cfg.search.argus.configured() {
        shortcuts(ui, a.cut_bottom(ARGUS));
    }
    if st.load_window != 0 {
        let n = st.incidents.recent(st.load_window).len();
        if n == 0 {
            ui.card(a);
            let alerts = &st.cfg.alerts;
            let note = if !alerts.load_alerts {
                format!("{} · {}", tr("Sustained load alerts"), tr("Off"))
            } else {
                format!("{} · {}", tr("CPU, memory or disk · 10 s"), smooth_core::i18n::percent(alerts.load_threshold))
            };
            ui.empty(a, g::CLOCK, tr("No alerts in this period"), &note);
            return;
        }
        let header = a.cut_top(32.);
        for (label, cell) in [tr("Time"), tr("Resource"), tr("Peak"), tr("Related process")].into_iter().zip(columns(header)) {
            ui.text(label, cell, 12., 600, ui.c.dim);
        }
        ui.out.body = Some((a, n as f32 * EVENT_ROW));
        return;
    }
    let mut total = live_height(st, metric);
    if metric == Island::Network {
        let mut row = a.cut_bottom(DISK_FOOTER);
        row.cut_top(3.);
        ui.button(row, Some(g::SPEED), tr("Resource Monitor"), Kind::Normal, Act::ResourceMonitor);
        total -= DISK_FOOTER;
    }
    if metric == Island::Disk {
        ui.button(a.cut_bottom(DISK_FOOTER), None, tr("Free up space"), Kind::Normal, Act::Url("ms-settings:storagesense".into()));
        total -= DISK_FOOTER;
    }
    ui.out.body = Some((a, total));
}

fn columns(mut row: Rect) -> [Rect; 4] {
    row = row.inset(12., 0.);
    [row.cut_left(82.), row.cut_left(86.), row.cut_left(66.), row]
}

fn incidents(ui: &Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    for (index, event) in st.incidents.recent(st.load_window).into_iter().enumerate() {
        let row = a.cut_top(EVENT_ROW);
        if !ui.p.sees(row) {
            continue;
        }
        if index % 2 == 0 {
            ui.p.fill(row.inset(0., 1.), 10., c.card);
        }
        let [time, resource, peak, process] = columns(row);
        ui.text(&event.time, time, 12.5, 500, c.dim);
        let label = match event.resource {
            Resource::Cpu => "CPU".to_owned(),
            Resource::Memory => tr("Memory").to_owned(),
            Resource::Disk(id) => format!("{} {id}", tr("Disk")),
        };
        ui.text(&label, resource, 12.5, 600, c.text);
        let level = f32::from(event.peak) / 100.;
        ui.text(&percent(level), peak, 13., 600, load_color(&c, level));
        ui.text(event.process.as_deref().filter(|s| !s.is_empty()).unwrap_or("—"), process, 12.5, 400, c.text);
    }
}

pub(super) fn body(ui: &mut Ui, metric: Island) {
    let st = ui.st;
    let mut a = ui.p.area();
    if st.load_window != 0 {
        return incidents(ui, a);
    }
    match metric {
        Island::Disk => {
            if st.stats.disks.is_empty() {
                ui.center(tr("Not available"), a, 13., 500, ui.c.dim);
            }
            for disk in &st.stats.disks {
                disk_card(ui, a.cut_top(DISK_ROW).cut_top(DISK_ROW - 10.), disk);
            }
            return;
        }
        Island::Gpu => {
            if st.stats.gpus.is_empty() {
                ui.center(tr("Not available"), a.cut_top(GPU_ROW), 13., 500, ui.c.dim);
            }
            for (id, gpu) in st.stats.gpus.iter().enumerate() {
                gpu_card(ui, a.cut_top(GPU_ROW).cut_top(GPU_ROW - 10.), gpu, id);
            }
        }
        Island::Memory | Island::Cpu => {
            load_chart(ui, a.cut_top(LOAD), if metric == Island::Memory { Metric::Memory } else { Metric::Cpu });
            a.cut_top(10.);
        }
        Island::Network => {
            network_chart(ui, a.cut_top(NETWORK));
            a.cut_top(10.);
        }
        _ => unreachable!(),
    }
    ranking(ui, a, metric);
}

fn process(ui: &Ui, mut row: Rect, index: usize, exe: &str) {
    ui.center(&(index + 1).to_string(), row.cut_left(22.), 11.5, 600, ui.c.dim);
    ui.picture(&IconRef::App(exe.into()), row.cut_left(28.).center(22., 22.));
    row.cut_left(7.);
    ui.text(&ui.st.app_name(exe), row, 13., 400, ui.c.text);
}

fn ranking(ui: &Ui, mut a: Rect, metric: Island) {
    let (st, c) = (ui.st, ui.c);
    let mut head = a.cut_top(34.);
    let (label, note) = match metric {
        Island::Cpu => (tr("Top 5 by CPU"), String::new()),
        Island::Memory => (tr("Top 5 by memory"), format!("{} / {}", bytes(st.stats.mem_used), bytes(st.stats.mem_total))),
        Island::Gpu => (tr("Top 5 by GPU"), tr("Busiest engine").into()),
        Island::Network => return network_ranking(ui, head, a),
        _ => unreachable!(),
    };
    let w = ui.p.measure(&note, 12., 500) + 8.;
    ui.right(&note, head.cut_right(w), 12., 500, c.dim);
    ui.text(label, head, 13., 600, c.text);
    let row = |a: &mut Rect, i, exe: &str, value: String| {
        let mut r = a.cut_top(PROCESS_ROW);
        ui.right(&value, r.cut_right(92.), 13., 600, c.text);
        process(ui, r, i, exe);
    };
    if metric == Island::Gpu {
        let Some(list) = &st.stats.gpu_top else {
            return ui.center(tr("Not available"), a, 13., 400, c.dim);
        };
        if list.is_empty() {
            return ui.center(tr("No activity"), a, 13., 400, c.dim);
        }
        for (i, p) in list.iter().take(TOP).enumerate() {
            row(&mut a, i, &p.exe, share(p.load));
        }
    } else {
        if st.top.is_empty() {
            return ui.center(tr("No numbers yet"), a, 13., 400, c.dim);
        }
        for (i, p) in st.top.iter().take(TOP).enumerate() {
            row(&mut a, i, &p.exe, if metric == Island::Memory { bytes(p.memory) } else { share(p.cpu) });
        }
    }
}

fn rate(value: Option<f64>) -> String {
    match value {
        Some(v) if (0.0..1024.0).contains(&v) => format!("{v:.0} B{}", tr("/s")),
        Some(v) if v.is_finite() && v >= 1024.0 => speed(v),
        _ => "—".into(),
    }
}

// A list ranked by established connections is not a throughput sample.
fn network_ranking(ui: &Ui, mut head: Rect, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let list = st.stats.net_top.as_deref();
    let counts = list.and_then(|v| v.first()).is_some_and(|p| p.down.is_none());
    if counts {
        ui.right(tr("Established"), head.cut_right(98.), 12., 500, c.dim);
        ui.right(tr("Speed unavailable"), head.cut_right(128.), 12., 600, c.warn);
        ui.text(tr("Top 5 by TCP connections"), head, 13., 600, c.text);
    } else {
        ui.right(tr("Upload"), head.cut_right(96.), 12., 500, c.good);
        ui.right(tr("Download"), head.cut_right(96.), 12., 500, c.accent);
        ui.text(tr("Top 5 by TCP traffic"), head, 13., 600, c.text);
    }
    let Some(list) = list else {
        return ui.center(tr("Not available"), a, 13., 400, c.dim);
    };
    if list.is_empty() {
        return ui.center(tr("No activity"), a, 13., 400, c.dim);
    }
    for (i, p) in list.iter().take(TOP).enumerate() {
        let mut row = a.cut_top(PROCESS_ROW);
        if counts {
            ui.right(&p.connections.to_string(), row.cut_right(98.), 13., 600, c.text);
        } else {
            ui.right(&rate(p.up), row.cut_right(96.), 12.5, 600, c.text);
            ui.right(&rate(p.down), row.cut_right(96.), 12.5, 600, c.text);
        }
        process(ui, row, i, &p.exe);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_platform::util::SystemLook;

    #[test]
    fn monitor_keeps_the_frame_and_scrolls_excess_rows() {
        let mut st = State::new(Default::default(), SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None });
        let mut ctx = Ctx { w: 1366., h: 768., monitor: 1, apps: 1 };
        let unbound = size(&st, ctx, Island::Network).1;
        st.cfg.search.argus.path = r"C:\Test\argus.exe".into();
        st.cfg.search.argus.sha256 = "a".repeat(64);
        assert_eq!(size(&st, ctx, Island::Network).1, unbound + ARGUS);
        st.stats.disks.resize(12, Default::default());
        st.stats.gpus.resize(4, Default::default());
        ctx.h = 540.;
        for window in [0, 1, 24] {
            st.load_window = window;
            for metric in [Island::Cpu, Island::Memory, Island::Gpu, Island::Network, Island::Disk] {
                let (_, h) = size(&st, ctx, metric);
                let viewport = h - PAD * 2. - TABS - WINDOW - ARGUS;
                assert!(viewport > DISK_FOOTER && h <= ctx.h - 90.);
                assert!(live_height(&st, metric) > viewport);
            }
        }
    }

    #[test]
    fn missing_tcp_rates_are_distinct_from_idle_and_light_traffic() {
        assert_eq!(rate(None), "—");
        assert_eq!(rate(Some(f64::NAN)), "—");
        assert_eq!(rate(Some(-1.)), "—");
        assert_ne!(rate(None), rate(Some(0.)));
        assert!(rate(Some(80.)).starts_with("80 B"));
        assert_eq!(rate(Some(2048.)), speed(2048.));
    }
}
