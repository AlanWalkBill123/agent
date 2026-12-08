//! Enhanced fork: the Windows exposure collector (see `src/exposure/mod.rs`).
//!
//! `GetExtendedTcpTable` / `GetExtendedUdpTable` list every listener and
//! bound UDP socket of the machine to any caller: as LocalService, with the
//! service's privileges trimmed to SeChangeNotifyPrivilege, they returned all
//! 68 endpoints an Administrator saw (Phase 11.0). The owner-PID table class
//! is the one Windows offers for both families; the PID is read past and never
//! kept, and no process is opened.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID,
    MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDP6TABLE_OWNER_PID,
    MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use crate::exposure::{Observation, Proto, Status, Tally, MAX_ENDPOINTS};

/// Windows' default dynamic port range (`netsh int ipv4 show dynamicport udp`).
const EPHEMERAL: (u16, u16) = (49152, 65535);

/// One table, whole, in a buffer aligned for the structures read from it.
fn table(tcp: bool, v6: bool) -> Result<Vec<u64>, u32> {
    let family = u32::from(if v6 { AF_INET6 } else { AF_INET });
    let mut size: u32 = 0;
    let mut buf: Vec<u64> = Vec::new();
    // The table can grow between the size query and the read; a few tries.
    for _ in 0..5 {
        buf.resize((size as usize).div_ceil(8), 0);
        let p = if buf.is_empty() { std::ptr::null_mut() } else { buf.as_mut_ptr().cast() };
        // SAFETY: `p` is null with `size` 0, or points to `size` writable
        // bytes; the call writes at most `size` bytes and updates it.
        let rc = unsafe {
            if tcp {
                GetExtendedTcpTable(p, &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0)
            } else {
                GetExtendedUdpTable(p, &mut size, 0, family, UDP_TABLE_OWNER_PID, 0)
            }
        };
        match rc {
            NO_ERROR => return Ok(buf),
            ERROR_INSUFFICIENT_BUFFER => continue,
            other => return Err(other),
        }
    }
    Err(ERROR_INSUFFICIENT_BUFFER)
}

/// The port as the tables hold it: network byte order in the low 16 bits.
fn port(p: u32) -> u16 {
    u16::from_be(p as u16)
}

/// Rows of one table as (address, port). The count is checked against the
/// buffer so a short table cannot be read past its end.
fn rows(buf: &[u64], tcp: bool, v6: bool) -> Option<Vec<(IpAddr, u16)>> {
    let bytes = buf.len() * 8;
    let base = buf.as_ptr().cast::<u8>();
    if bytes < 4 {
        return Some(Vec::new());
    }
    // SAFETY: the buffer holds at least the 4-byte count.
    let n = unsafe { *(base.cast::<u32>()) } as usize;
    // SAFETY (each arm): `n` rows of the row type follow the table header
    // inside the buffer, which is 8-byte aligned as every row type requires.
    macro_rules! read {
        ($table:ty, $row:ty, $f:expr) => {{
            let header = std::mem::offset_of!($table, table);
            if header + n.checked_mul(std::mem::size_of::<$row>())? > bytes {
                return None;
            }
            let first = unsafe { base.add(header).cast::<$row>() };
            (0..n).map(|i| $f(unsafe { &*first.add(i) })).collect::<Vec<_>>()
        }};
    }
    Some(match (tcp, v6) {
        (true, false) => read!(MIB_TCPTABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, |r: &MIB_TCPROW_OWNER_PID| {
            (IpAddr::V4(Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes())), port(r.dwLocalPort))
        }),
        (true, true) => read!(MIB_TCP6TABLE_OWNER_PID, MIB_TCP6ROW_OWNER_PID, |r: &MIB_TCP6ROW_OWNER_PID| {
            (IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)), port(r.dwLocalPort))
        }),
        (false, false) => read!(MIB_UDPTABLE_OWNER_PID, MIB_UDPROW_OWNER_PID, |r: &MIB_UDPROW_OWNER_PID| {
            (IpAddr::V4(Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes())), port(r.dwLocalPort))
        }),
        (false, true) => {
            read!(MIB_UDP6TABLE_OWNER_PID, MIB_UDP6ROW_OWNER_PID, |r: &MIB_UDP6ROW_OWNER_PID| {
                (IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)), port(r.dwLocalPort))
            })
        }
    })
}

pub fn observe(_local: Option<SocketAddr>) -> Observation {
    let started = Instant::now();
    let mut tally = Tally::default();
    let mut sources = Vec::new();
    let mut status = Status::Ok;
    let mut reason = String::new();
    let mut count = 0u64;
    for (name, tcp, v6) in
        [("tcp", true, false), ("tcp6", true, true), ("udp", false, false), ("udp6", false, true)]
    {
        let outcome = match table(tcp, v6) {
            Ok(buf) => match rows(&buf, tcp, v6) {
                Some(list) => {
                    count += list.len() as u64;
                    for (addr, p) in list {
                        // The UDP table lists every bound socket; one with no
                        // port is not reachable at all.
                        if p != 0 || tcp {
                            tally.add(if tcp { Proto::Tcp } else { Proto::Udp }, addr, p);
                        }
                    }
                    "ok"
                }
                None => {
                    status = status.worst(Status::Failed);
                    "malformed"
                }
            },
            Err(ERROR_ACCESS_DENIED) => {
                status = status.worst(Status::Denied);
                "denied"
            }
            Err(e) => {
                status = status.worst(Status::Failed);
                if reason.is_empty() {
                    reason = format!("{name}: Windows error {e}");
                }
                "error"
            }
        };
        sources.push((name, outcome));
    }
    if tally.truncated {
        status = status.worst(Status::Partial);
        reason = format!("more than {MAX_ENDPOINTS} endpoints; the rest are not listed");
    }
    let truncated = tally.truncated;
    Observation {
        status,
        reason,
        // The tables are the machine's; Windows has no network namespaces for
        // a service to be confined to.
        scope: "host".into(),
        check: "n/a",
        sources,
        endpoints: tally.finish(EPHEMERAL),
        truncated,
        rows: count,
        ephemeral: EPHEMERAL,
        cost_us: started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listener_opened_here_is_seen_and_nothing_names_a_process() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let u = std::net::UdpSocket::bind("[::1]:0").unwrap();
        let o = observe(None);
        assert_eq!(o.status, Status::Ok, "{}", o.reason);
        let has = |proto, a: SocketAddr| {
            o.endpoints.iter().any(|e| e.proto == proto && e.addr == a.ip() && e.port == a.port())
        };
        assert!(has(Proto::Tcp, l.local_addr().unwrap()));
        assert!(has(Proto::Udp, u.local_addr().unwrap()));
        assert_eq!(o.sources.len(), 4);
    }
}
