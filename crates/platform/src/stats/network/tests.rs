use super::*;

fn socket(pid: u32, v6: bool) -> Connection {
    Connection { pid, born: 50, local_port: 7, v6 }
}
fn app(pid: u32) -> Option<(String, u64)> {
    Some((format!("program-{}", pid / 2), 1))
}

#[test]
fn tcp_uses_elapsed_time_and_groups_processes_and_families() {
    let mut monitor = Monitor::default();
    let start = Instant::now();
    let rows = |n| vec![(socket(20, false), Some((n, 4))), (socket(20, true), Some((7, n))), (socket(21, false), Some((4, n))), (socket(30, true), Some((4 * n, 5)))];
    let first = monitor.rank(rows(10), start, app).unwrap();
    assert_eq!((first[0].down, first[0].up, first[0].connections), (None, None, 3));
    let live = monitor.rank(rows(20), start + Duration::from_secs(2), app).unwrap();
    assert_eq!(live, [NetProcess { exe: "program-15".into(), connections: 1, down: Some(20.), up: Some(0.) }, NetProcess { exe: "program-10".into(), connections: 3, down: Some(5.), up: Some(10.) },]);
    let stale = monitor.rank(rows(30), start + Duration::from_secs(8), app).unwrap();
    assert!(stale.iter().all(|p| p.down.is_none() && p.up.is_none()));
}

#[test]
fn no_counter_resets_or_ambiguous_sockets_become_apparent_bytes() {
    let mut monitor = Monitor::default();
    let start = Instant::now();
    let mut sample = |sec, created, data: &[Option<Bytes>]| {
        let rows = data.iter().map(|v| (socket(15, false), *v)).collect();
        monitor.rank(rows, start + Duration::from_secs(sec), |_| Some(("app".into(), created)))
    };
    assert_eq!(sample(0, 3, &[None]).unwrap()[0].down, None);
    assert_eq!(sample(1, 3, &[Some((100, 20))]).unwrap()[0].down, None);
    assert_eq!(sample(2, 3, &[Some((2, 25))]).unwrap()[0].down, None);
    assert_eq!(sample(3, 4, &[Some((200, 25))]).unwrap()[0].down, None);
    assert_eq!(sample(4, 4, &[Some((202, 27)), Some((222, 31))]).unwrap()[0].down, None);
    assert_eq!(sample(5, 4, &[Some((230, 40))]).unwrap()[0].down, None);
    assert_eq!(sample(6, 4, &[Some((230, 40))]).unwrap()[0].down, Some(0.));
    assert!(sample(7, 51, &[Some((230, 40))]).is_none());
    assert!(sample(8, 51, &[]).unwrap().is_empty());
}

#[test]
fn partial_coverage_neither_hides_valid_rates_nor_undercounts_a_program() {
    let mut monitor = Monitor::default();
    let start = Instant::now();
    let rows = vec![(socket(20, false), Some((3, 7))), (socket(20, true), None), (socket(30, true), Some((1, 2)))];
    monitor.rank(rows.clone(), start, app);
    let output = monitor.rank(rows, start + Duration::from_secs(1), app).unwrap();
    assert_eq!((output[0].down, output[0].up, output[0].connections), (Some(0.), Some(0.), 1));
    assert_eq!((output[1].down, output[1].up, output[1].connections), (None, None, 2));
}

#[test]
fn fallback_shows_five_real_connection_counts_not_zero_rates() {
    let mut monitor = Monitor::default();
    let sockets = (1..=8).flat_map(|n| (0..n).map(move |_| (socket(n * 10, true), None))).collect();
    let out = monitor.rank(sockets, Instant::now(), app).unwrap();
    assert_eq!(out.len(), 5);
    assert!(out.iter().all(|row| row.down.is_none() && row.up.is_none()));
    assert_eq!((out[0].connections, out[4].connections), (8, 4));
}

#[test]
fn only_successful_enabled_counter_reads_produce_data() {
    assert_eq!(counters(|_, _| 0), None);
    assert_eq!(
        counters(|rw, _| {
            rw[0] = 1;
            5
        }),
        None
    );
    assert_eq!(
        counters(|rw, data| {
            rw[0] = 1;
            let rx = std::mem::offset_of!(TCP_ESTATS_DATA_ROD_v0, DataBytesIn);
            let tx = std::mem::offset_of!(TCP_ESTATS_DATA_ROD_v0, DataBytesOut);
            data[rx..rx + 8].copy_from_slice(&13u64.to_ne_bytes());
            data[tx..tx + 8].copy_from_slice(&29u64.to_ne_bytes());
            0
        }),
        Some((13, 29))
    );
    assert_eq!(size_of::<Row6>(), 52);
}

#[test]
fn live_opt_in_is_bounded_and_releases_state() {
    let mut sampler = crate::stats::Sampler::default();
    let first = sampler.detailed(false, false, true, true, true);
    assert!(first.gpu_top.is_none());
    assert!(first.net_top.iter().flatten().all(|p| p.down.is_none() && p.up.is_none()));
    std::thread::sleep(Duration::from_millis(350));
    let next = sampler.detailed(false, false, true, true, true);
    let gpu = next.gpu_top.as_ref();
    let tcp = next.net_top.as_ref();
    let readable = sampler.tcp.as_ref().map(|m| m.previous.len());
    eprintln!(
        "GPU programs={:?}, TCP programs={:?}, readable byte counters={readable:?}, rates={}",
        gpu.map(Vec::len),
        tcp.map(Vec::len),
        tcp.is_some_and(|rows| rows.iter().any(|p| p.down.is_some()))
    );
    assert!(gpu.is_none_or(|rows| rows.len() <= 5 && rows.iter().all(|p| !p.exe.is_empty() && (0.0..=1.0).contains(&p.load))));
    assert!(tcp.is_none_or(|rows| rows.len() <= 5 && rows.iter().all(|p| !p.exe.is_empty() && p.connections > 0 && p.down.is_some() == p.up.is_some())));
    let off = sampler.sample(false, false);
    assert!(off.gpu_top.is_none() && off.net_top.is_none() && sampler.gpu.is_none() && sampler.tcp.is_none());
}
