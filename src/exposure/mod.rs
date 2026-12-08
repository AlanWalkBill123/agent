//! Enhanced fork (Phase 11): opt-in collection of this node's listening TCP and
//! bound UDP endpoints, for the hub's 暴露面监控. Built into the Windows agent
//! and the custom Linux edition (`--features custom-linux`); the default Linux
//! build compiles `off.rs` instead and behaves exactly as upstream's.
//!
//! What is collected, and what is not:
//! - protocol, local address, local port, the number of sockets sharing them,
//!   and whether a UDP port lies in the ephemeral range;
//! - never process names, PIDs, users, command lines, remote addresses,
//!   environment variables or configuration.
//!
//! Collection runs only when root (Linux: `MONITOR_EXPOSURE=1` in the root-owned
//! env file, or `--exposure`) or an Administrator (Windows: `install
//! --exposure on`) enabled it on this node. The hub can neither enable it nor
//! change what it collects: it only learns, from the hello, whether it is on.
//!
//! A collection is never "all ports closed" by default: every source's outcome
//! travels with it, and the hub derives a disappearance only from complete,
//! correctly scoped collections (see `Status`).

#[cfg(not(windows))]
mod linux;
#[cfg(not(windows))]
use linux as platform;
#[cfg(windows)]
#[path = "../windows/exposure.rs"]
mod platform;

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

/// One collection every quarter hour.
pub const INTERVAL: Duration = Duration::from_secs(15 * 60);
/// No two collections, and no two full snapshots, closer than this, whatever
/// reconnects or the hub ask for.
pub const MIN_SPACING: Duration = Duration::from_secs(5 * 60);
/// Distinct endpoints kept per collection; more marks it partial.
pub const MAX_ENDPOINTS: usize = 1024;
/// A collection that has read for this long stops and is marked partial.
#[cfg_attr(windows, allow(dead_code))]
pub const TIME_LIMIT: Duration = Duration::from_secs(2);
/// A serialized snapshot stays under this, well inside the 64 KiB frame both
/// sides accept (`MAX_MESSAGE`). 1,024 worst-case IPv6 entries take 59 KiB.
pub const WIRE_BUDGET: usize = 62 * 1024;
/// The protocol version of `exposure.snapshot` and `exposure.fresh`.
pub const VERSION: u32 = 1;
/// Announced in the hello as `features`.
pub const FEATURE: &str = "exposure.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    fn code(self) -> &'static str {
        match self {
            Proto::Tcp => "t",
            Proto::Udp => "u",
        }
    }
}

/// One listening (TCP) or bound, unconnected (UDP) local address and port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub proto: Proto,
    pub addr: IpAddr,
    pub port: u16,
    /// Sockets sharing the address and port (SO_REUSEPORT, one per family on
    /// some stacks, worker processes).
    pub sockets: u32,
    /// A UDP port inside the local ephemeral range: probably a client's
    /// temporary socket. The hub does not notify these by default.
    pub ephemeral: bool,
}

/// How a collection went, as a whole. Only `Ok` is complete; the hub treats
/// every other state as unknown for anything not seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(windows, allow(dead_code))]
pub enum Status {
    /// Every source read whole and the view is of this agent's own network
    /// namespace. Possibly empty.
    Ok,
    /// Something was cut short: the endpoint cap, the time limit, a
    /// malformed row. What is listed was seen; what is not may still exist.
    Partial,
    /// A source refused to be read.
    Denied,
    /// This system offers no way to read the tables (or hides the IPv4 TCP
    /// table, which is never legitimately absent).
    Unsupported,
    /// Reading failed for another reason.
    Failed,
    /// The tables were read, but whether they describe the namespace this
    /// agent's own connection lives in could not be established.
    ScopeUnknown,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Partial => "partial",
            Status::Denied => "denied",
            Status::Unsupported => "unsupported",
            Status::Failed => "failed",
            Status::ScopeUnknown => "scope_unknown",
        }
    }

    /// The worse of two outcomes, for combining sources.
    fn worst(self, other: Status) -> Status {
        let rank = |s: Status| match s {
            Status::Ok => 0,
            Status::Partial => 1,
            Status::ScopeUnknown => 2,
            Status::Denied => 3,
            Status::Unsupported => 4,
            Status::Failed => 5,
        };
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// What a platform collector returns.
#[derive(Clone, Debug)]
pub struct Observation {
    pub status: Status,
    /// Human-readable, English, at most a line; empty when `Ok`.
    pub reason: String,
    /// The network namespace read (`net:[…]` on Linux, `host` on Windows), or
    /// empty when unknown.
    pub scope: String,
    /// The self-check: `ok` when this agent's own hub connection was found in
    /// the tables read, `failed` when it was not, `n/a` where there is nothing
    /// to check.
    pub check: &'static str,
    /// Each source (`tcp`, `tcp6`, `udp`, `udp6`) and its outcome: `ok`,
    /// `absent` (IPv6 disabled), `missing`, `denied`, `error`, `truncated`,
    /// `malformed`, `slow`.
    pub sources: Vec<(&'static str, &'static str)>,
    pub endpoints: Vec<Endpoint>,
    pub truncated: bool,
    /// Table rows read, connections included.
    pub rows: u64,
    /// The ephemeral port range applied to UDP.
    pub ephemeral: (u16, u16),
    /// Wall-clock cost of the collection, in microseconds.
    pub cost_us: u64,
}

/// Endpoint aggregation shared by the platform collectors.
#[derive(Default)]
pub(crate) struct Tally {
    map: BTreeMap<(Proto, IpAddr, u16), u32>,
    pub truncated: bool,
}

impl Tally {
    pub fn add(&mut self, proto: Proto, addr: IpAddr, port: u16) {
        // A dual-stack `::ffff:a.b.c.d` binding is the IPv4 address it maps.
        let addr = match addr {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            v4 => v4,
        };
        let key = (proto, addr, port);
        if let Some(n) = self.map.get_mut(&key) {
            *n = n.saturating_add(1);
        } else if self.map.len() < MAX_ENDPOINTS {
            self.map.insert(key, 1);
        } else {
            self.truncated = true;
        }
    }

    pub fn finish(self, ephemeral: (u16, u16)) -> Vec<Endpoint> {
        let mut list: Vec<Endpoint> = self
            .map
            .into_iter()
            .map(|((proto, addr, port), sockets)| Endpoint {
                proto,
                addr,
                port,
                sockets,
                ephemeral: proto == Proto::Udp && (ephemeral.0..=ephemeral.1).contains(&port),
            })
            .collect();
        list.sort_by(order);
        list
    }
}

/// Most significant first, so a snapshot cut to fit keeps what matters: TCP
/// before UDP, other addresses before loopback, persistent UDP before
/// ephemeral, then by port and address.
fn order(a: &Endpoint, b: &Endpoint) -> std::cmp::Ordering {
    let key = |e: &Endpoint| (e.addr.is_loopback(), e.ephemeral, e.proto, e.port, e.addr);
    key(a).cmp(&key(b))
}

/// One collection with its identity: which agent process (`run`), which of its
/// collections (`seq`), when (`at`, Unix seconds), and a digest of everything
/// the hub would compare.
#[derive(Clone, Debug)]
pub struct Collection {
    pub seq: u64,
    pub at: u64,
    pub obs: Observation,
    pub digest: String,
}

fn digest(obs: &Observation) -> String {
    let mut text = format!("{}|{}|{}|{}\n", obs.status.as_str(), obs.scope, obs.check, obs.truncated);
    for e in &obs.endpoints {
        text.push_str(&format!(
            "{} {} {} {} {}\n",
            e.proto.code(),
            e.addr,
            e.port,
            e.sockets,
            u8::from(e.ephemeral)
        ));
    }
    let d = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Sixteen hex digits from the system's random source, naming this process
/// so the hub can tell a restarted agent's `seq` 1 from a replay.
fn run_id() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 8];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        // Not expected; the time still separates two processes.
        b = (unix_now() ^ u64::from(std::process::id())).to_be_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Collection {
    fn header(&self, run: &str) -> serde_json::Map<String, Value> {
        let o = &self.obs;
        let mut m = serde_json::Map::new();
        m.insert("v".into(), VERSION.into());
        m.insert("run".into(), run.into());
        m.insert("seq".into(), self.seq.into());
        m.insert("at".into(), self.at.into());
        m.insert("status".into(), o.status.as_str().into());
        m.insert("reason".into(), o.reason.clone().into());
        m.insert("scope".into(), o.scope.clone().into());
        m.insert("check".into(), o.check.into());
        m.insert("sources".into(), json!(o.sources.iter().map(|(n, s)| [n, s]).collect::<Vec<_>>()));
        m.insert("truncated".into(), o.truncated.into());
        m.insert("rows".into(), o.rows.into());
        m.insert("eph".into(), json!([o.ephemeral.0, o.ephemeral.1]));
        m.insert("cost_us".into(), o.cost_us.into());
        m.insert("n".into(), o.endpoints.len().into());
        m.insert("digest".into(), self.digest.clone().into());
        m
    }

    /// `exposure.snapshot`: the whole collection, cut to [`WIRE_BUDGET`] if it
    /// would not fit (which marks it partial).
    pub fn snapshot(&self, run: &str) -> String {
        let mut c = self.clone();
        loop {
            let mut m = c.header(run);
            let list: Vec<Value> = c
                .obs
                .endpoints
                .iter()
                .map(|e| {
                    json!([e.proto.code(), e.addr.to_string(), e.port, e.sockets, u8::from(e.ephemeral)])
                })
                .collect();
            m.insert("endpoints".into(), Value::Array(list));
            let text = json!({"method": "exposure.snapshot", "params": m}).to_string();
            if text.len() <= WIRE_BUDGET || c.obs.endpoints.is_empty() {
                return text;
            }
            let keep = c.obs.endpoints.len() * WIRE_BUDGET / text.len();
            c.obs.endpoints.truncate(keep.min(c.obs.endpoints.len() - 1));
            c.obs.truncated = true;
            c.obs.status = c.obs.status.worst(Status::Partial);
            if c.obs.reason.is_empty() {
                c.obs.reason = "snapshot cut to fit one message".into();
            }
            c.digest = digest(&c.obs);
        }
    }

    /// `exposure.fresh`: a new collection identical to the last snapshot sent.
    pub fn fresh(&self, run: &str) -> String {
        json!({"method": "exposure.fresh", "params": self.header(run)}).to_string()
    }
}

/// The agent's side of the exposure protocol for one process. Collections
/// survive reconnects; what was sent is tracked per connection.
pub struct Exposure {
    enabled: bool,
    run: String,
    seq: u64,
    last: Option<Collection>,
    collected_at: Option<Instant>,
    /// The digest of the last full snapshot sent on this connection.
    sent_digest: Option<String>,
    full_sent_at: Option<Instant>,
    /// The hub asked for a full snapshot that the spacing held back.
    resync_owed: bool,
    /// This connection's hub announced that it reads exposure messages.
    hub: bool,
    due: Instant,
}

impl Exposure {
    pub fn new(enabled: bool) -> Self {
        if enabled {
            eprintln!(
                "exposure collection is enabled on this node: listening endpoints are reported every {} minutes",
                INTERVAL.as_secs() / 60
            );
        }
        Exposure {
            enabled,
            run: run_id(),
            seq: 0,
            last: None,
            collected_at: None,
            sent_digest: None,
            full_sent_at: None,
            resync_owed: false,
            hub: false,
            due: Instant::now(),
        }
    }

    /// Adds `features` and the opt-in state to a hello. Old hubs ignore both.
    pub fn extend_hello(&self, hello: &mut Value) {
        if let Some(fields) = hello.as_object_mut() {
            fields.insert("features".into(), json!([FEATURE]));
            fields.insert("exposure".into(), (if self.enabled { "on" } else { "off" }).into());
            #[cfg(feature = "custom-linux")]
            crate::custom::extend_hello(fields);
        }
    }

    /// A new connection: nothing is sent until its hub says it reads
    /// exposure messages; then the first is always a full snapshot.
    pub fn start_session(&mut self) {
        self.sent_digest = None;
        self.resync_owed = false;
        self.hub = false;
    }

    /// The hub's `capabilities`: whether it reads exposure messages. An
    /// official hub, or an older fork hub, does not, and receives none.
    pub fn hub_reads(&mut self, yes: bool) {
        if yes && !self.hub {
            self.due = Instant::now() + Duration::from_secs(2);
        }
        self.hub = yes;
    }

    /// Resolves when the next exposure message is due; never while disabled
    /// or before the hub has said it reads them.
    pub async fn wait(&self) {
        if self.enabled && self.hub {
            tokio::time::sleep_until(self.due).await
        } else {
            std::future::pending().await
        }
    }

    /// The hub asked for a full snapshot (it lacks the one a `fresh` refers
    /// to). Granted at once unless one went out within [`MIN_SPACING`], in
    /// which case it rides on the next collection.
    pub fn resync(&mut self) -> Option<Message> {
        if !self.enabled || !self.hub {
            return None;
        }
        let last = self.last.as_ref()?;
        if self.full_sent_at.is_some_and(|t| t.elapsed() < MIN_SPACING) {
            self.resync_owed = true;
            return None;
        }
        self.full_sent_at = Some(Instant::now());
        self.sent_digest = Some(last.digest.clone());
        Some(Message::Text(last.snapshot(&self.run).into()))
    }

    /// Called when [`Exposure::wait`] resolves: collects if one is due, and
    /// returns the message to send. `local` is this connection's own address,
    /// for the self-check.
    pub fn tick(&mut self, local: Option<SocketAddr>) -> Option<Message> {
        if !self.enabled || !self.hub {
            return None;
        }
        let recent = self.collected_at.is_some_and(|t| t.elapsed() < MIN_SPACING);
        if !recent || self.last.is_none() {
            let obs = platform::observe(local);
            self.seq += 1;
            let digest = digest(&obs);
            if obs.status != Status::Ok {
                eprintln!("exposure collection {}: {} {}", self.seq, obs.status.as_str(), obs.reason);
            }
            self.last = Some(Collection { seq: self.seq, at: unix_now(), obs, digest });
            self.collected_at = Some(Instant::now());
        }
        self.due = self.collected_at.map_or_else(Instant::now, |t| t + INTERVAL);
        let last = self.last.as_ref()?;
        // A change is sent whenever it is collected: collections are already
        // spaced, and changes are what the hub is for. The spacing above
        // applies to resends the hub asks for.
        let full = self.resync_owed || self.sent_digest.as_deref() != Some(last.digest.as_str());
        if full {
            self.resync_owed = false;
            self.full_sent_at = Some(Instant::now());
            self.sent_digest = Some(last.digest.clone());
            Some(Message::Text(last.snapshot(&self.run).into()))
        } else {
            Some(Message::Text(last.fresh(&self.run).into()))
        }
    }
}

/// `monitor-agent exposure-check`: one collection printed as the snapshot the
/// hub would receive, for checking a node before enabling collection. Reads
/// what the service would read; sends nothing.
pub fn check() -> anyhow::Result<()> {
    let obs = platform::observe(None);
    let c = Collection { seq: 1, at: unix_now(), digest: digest(&obs), obs };
    let text = c.snapshot("local-check");
    let v: Value = serde_json::from_str(&text)?;
    // One line, as the hub would receive it, for scripts to search.
    println!("{}", v["params"]);
    eprintln!(
        "{} endpoints, status {}, {} bytes on the wire, {} us",
        c.obs.endpoints.len(),
        c.obs.status.as_str(),
        text.len(),
        c.obs.cost_us
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn obs(endpoints: Vec<Endpoint>) -> Observation {
        Observation {
            status: Status::Ok,
            reason: String::new(),
            scope: "net:[4026531840]".into(),
            check: "ok",
            sources: vec![("tcp", "ok"), ("tcp6", "ok"), ("udp", "ok"), ("udp6", "ok")],
            endpoints,
            truncated: false,
            rows: 0,
            ephemeral: (32768, 60999),
            cost_us: 1,
        }
    }

    fn worst_v6(n: usize) -> Vec<Endpoint> {
        (0..n)
            .map(|i| Endpoint {
                proto: Proto::Udp,
                addr: IpAddr::V6(Ipv6Addr::new(
                    0xfdff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, i as u16,
                )),
                port: 65535,
                sockets: 65535,
                ephemeral: true,
            })
            .collect()
    }

    #[test]
    fn a_full_snapshot_of_the_longest_endpoints_fits_one_frame() {
        let c = Collection {
            seq: u64::MAX,
            at: u64::MAX,
            digest: digest(&obs(worst_v6(MAX_ENDPOINTS))),
            obs: obs(worst_v6(MAX_ENDPOINTS)),
        };
        let text = c.snapshot("0123456789abcdef");
        assert!(text.len() <= WIRE_BUDGET, "{} bytes", text.len());
        assert!(text.len() < 64 * 1024);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["params"]["endpoints"].as_array().unwrap().len(),
            MAX_ENDPOINTS,
            "nothing had to be cut"
        );
        assert_eq!(v["params"]["status"], "ok");
    }

    #[test]
    fn a_snapshot_too_large_for_a_frame_is_cut_and_marked_partial() {
        let mut o = obs(worst_v6(MAX_ENDPOINTS));
        o.reason = "x".repeat(8_000);
        let c = Collection { seq: 1, at: 1, digest: digest(&o), obs: o };
        let text = c.snapshot("r");
        assert!(text.len() <= WIRE_BUDGET);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["params"]["status"], "partial");
        assert_eq!(v["params"]["truncated"], true);
        assert!(v["params"]["endpoints"].as_array().unwrap().len() < MAX_ENDPOINTS);
        assert_ne!(v["params"]["digest"], c.digest, "the digest describes what was sent");
    }

    #[test]
    fn the_tally_merges_mapped_addresses_counts_sockets_and_stops_at_the_cap() {
        let mut t = Tally::default();
        t.add(Proto::Tcp, IpAddr::V4(Ipv4Addr::UNSPECIFIED), 22);
        t.add(Proto::Tcp, IpAddr::V6(Ipv4Addr::UNSPECIFIED.to_ipv6_mapped()), 22);
        t.add(Proto::Udp, IpAddr::V4(Ipv4Addr::LOCALHOST), 40000);
        let list = t.finish((32768, 60999));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].sockets, 2);
        assert!(list[1].ephemeral && list[1].addr.is_loopback());
        let mut t = Tally::default();
        for p in 0..=MAX_ENDPOINTS as u16 {
            t.add(Proto::Tcp, IpAddr::V4(Ipv4Addr::UNSPECIFIED), p + 1);
        }
        assert!(t.truncated);
        assert_eq!(t.finish((1, 1)).len(), MAX_ENDPOINTS);
    }

    #[test]
    fn order_puts_exposed_tcp_first_and_ephemeral_loopback_udp_last() {
        let e = |proto, addr: IpAddr, port, ephemeral| Endpoint { proto, addr, port, sockets: 1, ephemeral };
        let mut list = [
            e(Proto::Udp, IpAddr::V4(Ipv4Addr::LOCALHOST), 50000, true),
            e(Proto::Udp, IpAddr::V4(Ipv4Addr::UNSPECIFIED), 53, false),
            e(Proto::Tcp, IpAddr::V4(Ipv4Addr::LOCALHOST), 5432, false),
            e(Proto::Tcp, IpAddr::V4(Ipv4Addr::UNSPECIFIED), 443, false),
        ];
        list.sort_by(order);
        assert_eq!(list.iter().map(|e| e.port).collect::<Vec<_>>(), [443, 53, 5432, 50000]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_starts_with_a_snapshot_then_sends_fresh_until_something_changes() {
        let mut x = Exposure::new(true);
        x.start_session();
        assert!(x.tick(None).is_none(), "nothing before the hub says it reads them");
        let silent = tokio::time::timeout(Duration::from_secs(3600), x.wait()).await;
        assert!(silent.is_err(), "an official hub never gets one");
        x.hub_reads(true);
        let first = x.tick(None).unwrap().into_text().unwrap();
        assert!(first.contains("exposure.snapshot"));
        assert_eq!(x.seq, 1);
        // Inside MIN_SPACING a reconnect resends the same collection rather
        // than collecting again.
        x.start_session();
        x.hub_reads(true);
        let again = x.tick(None).unwrap().into_text().unwrap();
        assert!(again.contains("exposure.snapshot") && again.contains("\"seq\":1"));
        tokio::time::advance(INTERVAL).await;
        let next = x.tick(None).unwrap().into_text().unwrap();
        assert_eq!(x.seq, 2, "a new collection");
        // The test host's sockets may change between two collections; either
        // message is right, and a fresh one names the new seq.
        assert!(next.contains("\"seq\":2"));
        // A resync right after a snapshot is deferred to the next tick.
        if next.contains("exposure.snapshot") {
            assert!(x.resync().is_none());
            assert!(x.resync_owed);
        }
    }

    #[tokio::test]
    async fn a_disabled_collector_sends_nothing_and_says_so_in_the_hello() {
        let mut x = Exposure::new(false);
        x.start_session();
        assert!(x.tick(None).is_none());
        assert!(x.resync().is_none());
        let mut hello = json!({"hostname": "h"});
        x.extend_hello(&mut hello);
        assert_eq!(hello["exposure"], "off");
        assert_eq!(hello["features"][0], FEATURE);
        let pending = tokio::time::timeout(Duration::from_millis(20), x.wait()).await;
        assert!(pending.is_err(), "wait never resolves while disabled");
    }
}
