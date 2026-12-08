//! Enhanced fork: the Linux exposure collector. Streams `/proc/net/{tcp,tcp6,
//! udp,udp6}` through a fixed buffer -- no external command, no privilege, no
//! process lookup. The unit's sandbox (`ProtectSystem=strict`, `ProtectHome`,
//! `PrivateDevices`, `NoNewPrivileges`, no capabilities) leaves these files
//! readable and complete for the host network namespace the agent runs in
//! (Phase 11.0, `reviews/phase11-feasibility`).
//!
//! Two sandbox settings the unit does not use would hide the truth, and are
//! recognised rather than reported as "nothing listens":
//! - `ProcSubset=pid` removes `/proc/net`: the IPv4 TCP table is never
//!   legitimately absent, so its absence is `Unsupported`, not empty.
//! - `PrivateNetwork=yes` shows a namespace of its own: the self-check looks
//!   for this agent's own hub connection, which a foreign namespace lacks.

use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use super::{Observation, Proto, Status, Tally, TIME_LIMIT};

/// Rows read per source before giving up; at the cost measured in Phase 11.0
/// (about 3.5 µs a row) this is far past [`TIME_LIMIT`] anyway.
const MAX_ROWS: u64 = 4_000_000;

const TCP_LISTEN: &str = "0A";
const TCP_ESTABLISHED: &str = "01";
const UDP_UNCONNECTED: &str = "07";

/// One row's local and remote endpoint and state, or None when malformed.
fn parse_row(line: &str) -> Option<(IpAddr, u16, u16, &str)> {
    let mut f = line.split_ascii_whitespace();
    let _slot = f.next()?.strip_suffix(':')?;
    let (local, port) = f.next()?.split_once(':')?;
    let (_remote, rport) = f.next()?.split_once(':')?;
    let state = f.next()?;
    if state.len() != 2 {
        return None;
    }
    Some((addr(local)?, u16::from_str_radix(port, 16).ok()?, u16::from_str_radix(rport, 16).ok()?, state))
}

/// The kernel prints each 32-bit word of an address with `%08X` in host byte
/// order, so a word's native-endian bytes are the address bytes on any host.
fn addr(hex: &str) -> Option<IpAddr> {
    let word = |i: usize| u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok().map(u32::to_ne_bytes);
    match hex.len() {
        8 => Some(IpAddr::V4(Ipv4Addr::from(word(0)?))),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            Some(IpAddr::V6(Ipv6Addr::from(b)))
        }
        _ => None,
    }
}

/// `ip_local_port_range`, or Linux's default when unreadable.
fn ephemeral_range() -> (u16, u16) {
    std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|s| {
            let mut it = s.split_ascii_whitespace().map(str::parse::<u16>);
            Some((it.next()?.ok()?, it.next()?.ok()?))
        })
        .filter(|(lo, hi)| lo <= hi)
        .unwrap_or((32768, 60999))
}

pub fn observe(local: Option<SocketAddr>) -> Observation {
    observe_in("/proc", local)
}

/// `root` is `/proc`, or a directory laid out like it in tests.
pub(crate) fn observe_in(root: &str, local: Option<SocketAddr>) -> Observation {
    let started = Instant::now();
    let ephemeral = ephemeral_range();
    let mut tally = Tally::default();
    let mut sources = Vec::new();
    let mut status = Status::Ok;
    let mut reason = String::new();
    let mut rows = 0u64;
    let mut own_found = false;
    let mut line = String::with_capacity(256);
    let mut v4_tcp_present = false;
    for (name, proto) in
        [("tcp", Proto::Tcp), ("tcp6", Proto::Tcp), ("udp", Proto::Udp), ("udp6", Proto::Udp)]
    {
        let path = format!("{root}/net/{name}");
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                let (src, st) = match e.kind() {
                    // IPv6 disabled at boot removes the v6 tables; with the
                    // IPv4 TCP table present that is a fact, not a failure.
                    ErrorKind::NotFound if name.ends_with('6') && v4_tcp_present => ("absent", Status::Ok),
                    ErrorKind::NotFound => ("missing", Status::Unsupported),
                    ErrorKind::PermissionDenied => ("denied", Status::Denied),
                    _ => ("error", Status::Failed),
                };
                if st != Status::Ok && reason.is_empty() {
                    reason = format!("{path}: {e}");
                }
                status = status.worst(st);
                sources.push((name, src));
                continue;
            }
        };
        if name == "tcp" {
            v4_tcp_present = true;
        }
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut outcome = "ok";
        let mut first = true;
        let mut read = 0u64;
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    outcome = "error";
                    status = status.worst(Status::Failed);
                    if reason.is_empty() {
                        reason = format!("{path}: {e}");
                    }
                    break;
                }
            }
            if std::mem::take(&mut first) {
                continue; // the column header
            }
            read += 1;
            if read > MAX_ROWS || started.elapsed() > TIME_LIMIT {
                outcome = if read > MAX_ROWS { "truncated" } else { "slow" };
                status = status.worst(Status::Partial);
                if reason.is_empty() {
                    reason = format!("{name}: stopped after {read} rows");
                }
                break;
            }
            let Some((ip, port, rport, state)) = parse_row(&line) else {
                outcome = "malformed";
                status = status.worst(Status::Partial);
                if reason.is_empty() {
                    reason = format!("{name}: unreadable row {read}");
                }
                continue;
            };
            match proto {
                Proto::Tcp if state == TCP_LISTEN => tally.add(proto, ip, port),
                Proto::Tcp if state == TCP_ESTABLISHED => {
                    if local.is_some_and(|l| l.port() == port && same(l.ip(), ip)) {
                        own_found = true;
                    }
                }
                Proto::Udp if state == UDP_UNCONNECTED && rport == 0 && port != 0 => {
                    tally.add(proto, ip, port)
                }
                _ => {}
            }
        }
        rows += read;
        sources.push((name, outcome));
    }
    let scope = std::fs::read_link(format!("{root}/self/ns/net"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let check = match local {
        None => "n/a",
        Some(_) if own_found => "ok",
        Some(_) => "failed",
    };
    if status == Status::Ok && (scope.is_empty() || check == "failed") {
        status = Status::ScopeUnknown;
        reason = if scope.is_empty() {
            "the network namespace could not be identified".into()
        } else {
            "this agent's own hub connection is not in the tables read: they may describe another network namespace".into()
        };
    }
    if tally.truncated {
        status = status.worst(Status::Partial);
        if reason.is_empty() {
            reason = format!("more than {} endpoints; the rest are not listed", super::MAX_ENDPOINTS);
        }
    }
    let truncated = tally.truncated || status == Status::Partial;
    Observation {
        status,
        reason,
        scope,
        check,
        sources,
        endpoints: tally.finish(ephemeral),
        truncated,
        rows,
        ephemeral,
        cost_us: started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
    }
}

/// The same address, a v4-mapped v6 one included.
fn same(a: IpAddr, b: IpAddr) -> bool {
    let canon = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    canon(a) == canon(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str =
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    fn le(ip: [u8; 4]) -> String {
        format!("{:08X}", u32::from_ne_bytes(ip))
    }

    fn row(i: usize, local: &str, lport: u16, remote: &str, rport: u16, st: &str) -> String {
        format!("{i:4}: {local}:{lport:04X} {remote}:{rport:04X} {st} 00000000:00000000 00:00000000 00000000     0        0 1{i} 1 0000000000000000 100 0 0 10 0\n")
    }

    fn fake_proc(files: &[(&str, String)]) -> tempdir::Dir {
        let d = tempdir::Dir::new();
        std::fs::create_dir_all(d.0.join("net")).unwrap();
        std::fs::create_dir_all(d.0.join("self/ns")).unwrap();
        std::os::unix::fs::symlink("net:[4026531840]", d.0.join("self/ns/net")).unwrap();
        for (name, body) in files {
            std::fs::write(d.0.join("net").join(name), body).unwrap();
        }
        // An IPv4 UDP table, empty, unless the test wrote one or hid TCP.
        if !files.is_empty() && !files.iter().any(|(n, _)| *n == "udp") {
            std::fs::write(d.0.join("net/udp"), HEAD).unwrap();
        }
        d
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let p = std::env::temp_dir().join(format!("exposure-test-{}-{n}", std::process::id()));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self) -> &str {
                self.0.to_str().unwrap()
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn addresses_decode_in_host_byte_order() {
        assert_eq!(addr(&le([127, 0, 0, 1])), Some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let v6 = "::1".parse::<Ipv6Addr>().unwrap().octets();
        let hex: String =
            v6.chunks(4).map(|c| format!("{:08X}", u32::from_ne_bytes(c.try_into().unwrap()))).collect();
        assert_eq!(addr(&hex), Some(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert_eq!(addr("XYZ"), None);
        assert_eq!(addr("0100007"), None);
    }

    #[test]
    fn listeners_and_unconnected_udp_are_kept_connections_are_not() {
        let any = le([0, 0, 0, 0]);
        let lo = le([127, 0, 0, 1]);
        let peer = le([10, 0, 0, 2]);
        let mine = le([10, 0, 0, 1]);
        let tcp = format!(
            "{HEAD}{}{}{}{}",
            row(0, &any, 22, &any, 0, "0A"),
            row(1, &lo, 5432, &any, 0, "0A"),
            row(2, &mine, 40000, &peer, 443, "01"),
            row(3, &mine, 22, &peer, 50000, "01"),
        );
        let udp =
            format!("{HEAD}{}{}", row(0, &any, 53, &any, 0, "07"), row(1, &mine, 41000, &peer, 53, "01"));
        let d = fake_proc(&[("tcp", tcp), ("udp", udp)]);
        let local: SocketAddr = "10.0.0.1:40000".parse().unwrap();
        let o = observe_in(d.path(), Some(local));
        assert_eq!(o.status, Status::Ok, "{}", o.reason);
        assert_eq!(o.check, "ok");
        assert_eq!(o.scope, "net:[4026531840]");
        assert_eq!(o.sources, [("tcp", "ok"), ("tcp6", "absent"), ("udp", "ok"), ("udp6", "absent")]);
        let got: Vec<_> = o.endpoints.iter().map(|e| (e.proto, e.addr.to_string(), e.port)).collect();
        assert_eq!(
            got,
            [
                (Proto::Tcp, "0.0.0.0".into(), 22),
                (Proto::Udp, "0.0.0.0".into(), 53),
                (Proto::Tcp, "127.0.0.1".into(), 5432)
            ]
        );
        assert_eq!(o.rows, 6);
    }

    #[test]
    fn a_hidden_ipv4_tcp_table_is_unsupported_never_an_empty_host() {
        let d = fake_proc(&[]);
        let o = observe_in(d.path(), None);
        assert_eq!(o.status, Status::Unsupported);
        assert!(o.endpoints.is_empty());
        assert_eq!(o.sources[0], ("tcp", "missing"));
    }

    #[test]
    fn tables_without_the_agents_own_connection_are_of_unknown_scope() {
        let any = le([0, 0, 0, 0]);
        let d = fake_proc(&[("tcp", format!("{HEAD}{}", row(0, &any, 22, &any, 0, "0A")))]);
        let o = observe_in(d.path(), Some("192.0.2.1:41000".parse().unwrap()));
        assert_eq!(o.status, Status::ScopeUnknown);
        assert_eq!(o.check, "failed");
        assert_eq!(o.endpoints.len(), 1, "what was read is still reported");
    }

    #[test]
    fn a_malformed_row_makes_the_collection_partial() {
        let any = le([0, 0, 0, 0]);
        let d = fake_proc(&[("tcp", format!("{HEAD}garbage\n{}", row(1, &any, 22, &any, 0, "0A")))]);
        let o = observe_in(d.path(), None);
        assert_eq!(o.status, Status::Partial);
        assert!(o.truncated);
        assert_eq!(o.sources[0], ("tcp", "malformed"));
        assert_eq!(o.endpoints.len(), 1);
    }

    #[test]
    fn the_real_tables_of_this_host_read_complete() {
        let o = observe(None);
        assert_eq!(o.status, Status::Ok, "{}", o.reason);
        assert!(o.scope.starts_with("net:["));
    }
}
