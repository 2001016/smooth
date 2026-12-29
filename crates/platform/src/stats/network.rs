//! Read-only TCP statistics. Never enable EStats or keep endpoint addresses.
//! A connection may disappear at any point; a missing counter is not zero traffic.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::NetworkManagement::IpHelper::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetProcess {
    pub exe: String,
    pub connections: u32,
    /// TCP payload bytes per second, only for programs with comparable samples.
    pub down: Option<f64>,
    pub up: Option<f64>,
}

/// The timestamp is TCP's creation time. The local port disambiguates simultaneous
/// connections; if this is still ambiguous the sample is not used for rates.
#[derive(Copy, Clone, Eq, PartialEq, Hash)]
struct Connection {
    pid: u32,
    born: i64,
    local_port: u16,
    v6: bool,
}

type Bytes = (u64, u64);

#[derive(Default)]
pub(super) struct Monitor {
    previous: HashMap<Connection, Option<(u64, Bytes)>>,
    last: Option<Instant>,
}

impl Monitor {
    pub(super) fn sample(&mut self) -> Option<Vec<NetProcess>> {
        let now = Instant::now();
        let mut rows = Vec::new();
        if !connections(false, &mut rows) || !connections(true, &mut rows) {
            *self = Self::default();
            return None;
        }
        self.rank(rows, now, super::identity)
    }

    fn rank(&mut self, rows: Vec<(Connection, Option<Bytes>)>, now: Instant, mut identify: impl FnMut(u32) -> Option<(String, u64)>) -> Option<Vec<NetProcess>> {
        let interval = self.last.replace(now).map(|t| now.saturating_duration_since(t)).filter(|d| (Duration::from_millis(20)..=Duration::from_secs(5)).contains(d));
        let mut current = HashMap::new();
        let mut programs = HashMap::<String, (u32, Option<Bytes>)>::new();
        let mut names = HashMap::new();
        let idle = rows.is_empty();
        for (key, bytes) in rows {
            let Some((exe, created)) = names.entry(key.pid).or_insert_with(|| identify(key.pid)) else { continue };
            if key.born > 0 && (key.born as u64) < *created {
                continue; // the socket predates this incarnation of the PID
            }
            let total = programs.entry(exe.clone()).or_insert((0, Some((0, 0))));
            total.0 += 1;
            let delta = bytes.filter(|_| key.born > 0).and_then(|(rx, tx)| {
                if current.insert(key, Some((*created, (rx, tx)))).is_some() {
                    current.insert(key, None);
                    return None;
                }
                let (old_created, (old_rx, old_tx)) = self.previous.get(&key).copied().flatten()?;
                if old_created != *created {
                    return None;
                }
                Some((rx.checked_sub(old_rx)?, tx.checked_sub(old_tx)?))
            });
            // Require comparable counters for every current socket of this program.
            // A connection elsewhere warming up must not hide a valid measurement.
            total.1 = total.1.zip(delta).map(|((rx, tx), (down, up))| (rx.saturating_add(down), tx.saturating_add(up)));
        }
        self.previous = current;
        if !idle && programs.is_empty() {
            return None;
        }
        let mut out: Vec<_> = programs
            .into_iter()
            .map(|(exe, (connections, bytes))| {
                let rates = bytes.zip(interval).map(|((rx, tx), d)| (rx as f64 / d.as_secs_f64(), tx as f64 / d.as_secs_f64()));
                NetProcess { exe, connections, down: rates.map(|r| r.0), up: rates.map(|r| r.1) }
            })
            .collect();
        let speed = |p: &NetProcess| p.down.unwrap_or_default() + p.up.unwrap_or_default();
        // Measured rates (including true zeroes) first. When the first row has
        // no rate the entire list is a ranking by established connection count.
        out.sort_by(|a, b| b.down.is_some().cmp(&a.down.is_some()).then(speed(b).total_cmp(&speed(a))).then(b.connections.cmp(&a.connections)).then(a.exe.cmp(&b.exe)));
        out.truncate(5);
        Some(out)
    }
}

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const MAX_COUNTERS: usize = 512;

/// GetExtendedTcpTable can grow between the size and data calls. Bound retries,
/// allocation and the number of EStats calls, even for a busy local server.
fn table(af: u32, class: TCP_TABLE_CLASS) -> Option<Vec<u64>> {
    let mut size = 0;
    let mut buffer = Vec::<u64>::new();
    for _ in 0..3 {
        let ptr = (!buffer.is_empty()).then(|| buffer.as_mut_ptr().cast());
        // SAFETY: size is initially zero; later it never exceeds the aligned allocation.
        let result = unsafe { GetExtendedTcpTable(ptr, &mut size, false, af, class, 0) };
        if result == 0 {
            return Some(buffer);
        }
        if result != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 || size > 16 * 1024 * 1024 {
            return None;
        }
        buffer.resize((size as usize).div_ceil(8), 0);
    }
    None
}

fn connections(v6: bool, output: &mut Vec<(Connection, Option<Bytes>)>) -> bool {
    let af = if v6 { AF_INET6 } else { AF_INET };
    // Module rows include connection creation times. Fall back to PID rows on
    // systems that restrict them, reporting counts alone in that case.
    let full = table(af, TCP_TABLE_OWNER_MODULE_CONNECTIONS);
    let timed = full.is_some();
    let Some(buffer) = full.or_else(|| table(af, TCP_TABLE_OWNER_PID_CONNECTIONS)) else { return false };
    if buffer.is_empty() {
        return false;
    }
    let count = buffer[0] as u32 as usize;
    macro_rules! collect {
        ($table:ty, $row:ty, $r:ident, $born:expr, $read:expr) => {{
            let start = std::mem::offset_of!($table, table);
            if count > (buffer.len() * 8).saturating_sub(start) / size_of::<$row>() {
                return false;
            }
            // SAFETY: these four Win32 tables are arrays of integer-only C structs.
            // Their offsets account for header padding; u64 gives adequate alignment.
            let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>().add(start).cast::<$row>(), count) };
            for $r in rows {
                if $r.dwState != MIB_TCP_STATE_ESTAB.0 as u32 || $r.dwOwningPid <= 4 {
                    continue;
                }
                let id = Connection { pid: $r.dwOwningPid, born: $born, local_port: $r.dwLocalPort as u16, v6 };
                let data = if id.born > 0 && output.len() < MAX_COUNTERS { $read } else { None };
                output.push((id, data));
            }
        }};
    }
    match (v6, timed) {
        (false, true) => collect!(MIB_TCPTABLE_OWNER_MODULE, MIB_TCPROW_OWNER_MODULE, r, r.liCreateTimestamp, read4(r)),
        (true, true) => collect!(MIB_TCP6TABLE_OWNER_MODULE, MIB_TCP6ROW_OWNER_MODULE, r, r.liCreateTimestamp, read6(r)),
        (false, false) => collect!(MIB_TCPTABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, r, 0, None),
        (true, false) => collect!(MIB_TCP6TABLE_OWNER_PID, MIB_TCP6ROW_OWNER_PID, r, 0, None),
    }
    true
}

#[repr(align(8))]
struct Data([u8; size_of::<TCP_ESTATS_DATA_ROD_v0>()]);

fn counters(read: impl FnOnce(&mut [u8], &mut [u8]) -> u32) -> Option<Bytes> {
    let mut enabled = [0u8; size_of::<TCP_ESTATS_DATA_RW_v0>()];
    let mut data = Data([0; size_of::<TCP_ESTATS_DATA_ROD_v0>()]);
    if read(&mut enabled, &mut data.0) != 0 || enabled[0] != 1 {
        return None;
    }
    // SAFETY: data is initialized, aligned and the exact size of this integer-only struct.
    let bytes = unsafe { &*data.0.as_ptr().cast::<TCP_ESTATS_DATA_ROD_v0>() };
    Some((bytes.DataBytesIn, bytes.DataBytesOut))
}

fn read4(r: &MIB_TCPROW_OWNER_MODULE) -> Option<Bytes> {
    let row = MIB_TCPROW_LH { Anonymous: MIB_TCPROW_LH_0 { dwState: r.dwState }, dwLocalAddr: r.dwLocalAddr, dwLocalPort: r.dwLocalPort, dwRemoteAddr: r.dwRemoteAddr, dwRemotePort: r.dwRemotePort };
    // SAFETY: the input row and both v0 output buffers outlive this synchronous query.
    counters(|rw, data| unsafe { GetPerTcpConnectionEStats(&row, TcpConnectionEstatsData, Some(rw), 0, None, 0, Some(data), 0) })
}

// The IPv6 binding in windows-rs requires the unused WinSock feature. Use
// the public iphlpapi.h / tcpmib.h ABI without adding a dependency.
#[repr(C)]
struct Row6 {
    state: u32,
    local: [u8; 16],
    local_scope: u32,
    local_port: u32,
    remote: [u8; 16],
    remote_scope: u32,
    remote_port: u32,
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetPerTcp6ConnectionEStats(
        row: *const Row6,
        kind: TCP_ESTATS_TYPE,
        rw: *mut u8,
        rw_ver: u32,
        rw_len: u32,
        ros: *mut u8,
        ros_ver: u32,
        ros_len: u32,
        data: *mut u8,
        data_ver: u32,
        data_len: u32,
    ) -> u32;
}

fn read6(r: &MIB_TCP6ROW_OWNER_MODULE) -> Option<Bytes> {
    let row =
        Row6 { state: r.dwState, local: r.ucLocalAddr, local_scope: r.dwLocalScopeId, local_port: r.dwLocalPort, remote: r.ucRemoteAddr, remote_scope: r.dwRemoteScopeId, remote_port: r.dwRemotePort };
    // SAFETY: same buffer layout and lifetime as IPv4; no optional static data requested.
    counters(|rw, data| unsafe { GetPerTcp6ConnectionEStats(&row, TcpConnectionEstatsData, rw.as_mut_ptr(), 0, rw.len() as u32, std::ptr::null_mut(), 0, 0, data.as_mut_ptr(), 0, data.len() as u32) })
}

#[cfg(test)]
mod tests;
