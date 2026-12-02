//! Windows metric collection (enhanced fork). Same interface as the Linux
//! `collect.rs`, used unchanged by `main.rs`, and read through Win32 APIs
//! rather than localized command output.
//!
//! The wire structs below must stay field-for-field identical to the Linux
//! ones; a test compares them against `../collect.rs`.
//!
//! Portions (CPU times, boot GUID, CPUID naming, firmware hints) are adapted
//! from monitor-agent-win, MIT licensed, Copyright (c) 2026 stqfdyr and
//! Copyright (c) 2026 Yeqingky. See THIRD_PARTY_NOTICES.md.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::Serialize;
use windows_sys::core::GUID;
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    ERROR_BUFFER_OVERFLOW, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, FILETIME, INVALID_HANDLE_VALUE,
    NO_ERROR,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetAdaptersAddresses, GetExtendedTcpTable, GetIfTable2, GetUdpStatisticsEx,
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    MIB_IF_ROW2, MIB_IF_TABLE2, MIB_UDPSTATS, TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::Networking::WinSock::{
    IpDadStatePreferred, IpSuffixOriginRandom, AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows_sys::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetVolumePathNamesForVolumeNameW,
};
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW, GetSystemInfo, GetTickCount64, GlobalMemoryStatusEx,
    MEMORYSTATUSEX, OSVERSIONINFOW, SYSTEM_INFO,
};
use windows_sys::Win32::System::Threading::{GetActiveProcessorCount, GetSystemTimes};

use crate::windows::{from_wide, from_wide_ptr, wide, AGENT_VERSION};

// ---- the wire structs, identical to collect.rs ----

#[derive(Serialize, PartialEq)]
pub struct Facts {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub virt: String,
    pub cpu_name: String,
    pub cpu_cores: u32,
    pub agent_version: String,
    /// The host's own addresses, public ones first; see [`pick`].
    pub ipv4: String,
    pub ipv6: String,
}

#[derive(Serialize)]
pub struct Metrics {
    /// The kernel's boot identifier and a digest of the counted interfaces;
    /// the hub re-baselines traffic when it changes. See `collect.rs`.
    pub boot_id: String,
    pub iface: String,
    pub uptime: u64,
    #[serde(serialize_with = "hundredths")]
    pub cpu: f32,
    #[serde(serialize_with = "hundredths_each")]
    pub load: [f32; 3],
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disk_total: u64,
    pub disk_used: u64,
    pub net_rx_total: u64,
    pub net_tx_total: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub tcp: u32,
    pub udp: u32,
    pub procs: u32,
}

fn hundredths<S: serde::Serializer>(value: &f32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f64(round2(*value))
}

fn hundredths_each<S: serde::Serializer>(values: &[f32; 3], s: S) -> Result<S::Ok, S::Error> {
    values.map(round2).serialize(s)
}

fn round2(value: f32) -> f64 {
    (f64::from(value) * 100.0).round() / 100.0
}

/// Logs a collection failure once per kind, so a metric the service cannot
/// read is reported in the log rather than silently sent as zero, without
/// writing the same line every second.
macro_rules! once {
    ($($arg:tt)*) => {{
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            eprintln!($($arg)*);
        }
    }};
}

// ---- interfaces ----

/// The traffic filter set by `--iface`, as on Linux: full adapter aliases
/// (`Ethernet`, `vEthernet (WSL)`, `以太网`) separated by commas; a plain
/// entry makes the list the whole answer, `-name` removes one from the default
/// set, exclusions win. Windows aliases may hold spaces and any script, so only
/// control characters and the separator are refused.
#[derive(Default)]
pub struct Ifaces {
    spec: String,
    only: Vec<String>,
    skip: Vec<String>,
}

impl Ifaces {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let entries: Vec<&str> = spec.split(',').map(str::trim).filter(|e| !e.is_empty()).collect();
        let mut ifaces = Self { spec: entries.join(","), ..Self::default() };
        for entry in entries {
            let (list, name) = match entry.strip_prefix('-') {
                Some(name) => (&mut ifaces.skip, name.trim()),
                None => (&mut ifaces.only, entry),
            };
            if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
                return Err(format!(
                    "--iface: {entry:?} is not an adapter name; give full adapter names separated by commas"
                ));
            }
            list.push(name.to_owned());
        }
        Ok(ifaces)
    }

    fn counts(&self, row: &Row) -> bool {
        if self.skip.contains(&row.name) {
            return false;
        }
        if !self.only.is_empty() {
            return self.only.contains(&row.name);
        }
        counted_by_default(row)
    }
}

/// One row of the kernel's interface table, as far as it matters here.
#[derive(Clone, Default)]
pub(crate) struct Row {
    luid: u64,
    pub(crate) name: String,
    description: String,
    if_type: u32,
    /// NDIS: backed by a hardware (PnP) miniport. A VM's virtio, netvsc, ENA or
    /// vmxnet3 adapter is one; WSL, Hyper-V host vNICs and most VPNs are not.
    hardware: bool,
    /// NDIS: a lightweight-filter module bound over another adapter, such as
    /// "Ethernet-WFP Native MAC Layer LightWeight Filter-0000". It sees the
    /// very packets of the adapter beneath it.
    filter: bool,
    up: bool,
    rx: u64,
    tx: u64,
    index: u32,
    mac: Vec<u8>,
    /// Repeats another counted adapter's bytes; see [`mark_mirrors`].
    mirror: bool,
}

/// IF_TYPE values never counted by default: software loopback, tunnels
/// (Teredo, 6to4, IP-HTTPS, many VPNs), and proprietary virtual adapters
/// (Wintun / WireGuard, among others).
const SKIP_TYPES: &[u32] = &[24, 131, 53];

/// Adapter names of virtual networks and VPNs, matched case-insensitively
/// against the alias and the description. Their bytes either never leave the
/// machine or cross the wire a second time inside a physical adapter.
const VIRTUAL_WORDS: &[&str] = &[
    "loopback",
    "teredo",
    "isatap",
    "6to4",
    "ip-https",
    "wsl",
    "vethernet",
    "default switch",
    "hyper-v virtual",
    "docker",
    "virtualbox",
    "vmware network adapter",
    "vmnet",
    "wireguard",
    "wintun",
    "tailscale",
    "zerotier",
    "tap-windows",
    "openvpn",
    "nordlynx",
    "cloudflare warp",
    "npcap",
];

fn virtual_name(row: &Row) -> bool {
    let text = format!("{}\n{}", row.name, row.description).to_lowercase();
    VIRTUAL_WORDS.iter().any(|w| text.contains(w))
}

/// The default traffic rule: each byte on the wire once. Counting every row of
/// `GetIfTable2` would count the same packets on the adapter and again on each
/// lightweight filter bound over it (WFP, QoS, Npcap...), and VPN payload both
/// inside the tunnel and inside the physical adapter carrying it.
fn counted_by_default(row: &Row) -> bool {
    row.hardware && !row.filter && !row.mirror && !SKIP_TYPES.contains(&row.if_type) && !virtual_name(row)
}

/// Hyper-V SR-IOV, which Azure calls accelerated networking, presents each
/// NIC twice. One is the synthetic adapter. The other is the virtual function
/// bonded beneath it, with the same MAC address, whose counters repeat the
/// synthetic one's. Measured on a GitHub runner, counting both doubled the
/// traffic.
///
/// Linux leaves out such a VF by its kernel `master` link. Here, of hardware
/// adapters sharing a MAC, only one is counted: the Hyper-V synthetic adapter
/// where there is one, otherwise the lowest interface index.
fn mark_mirrors(rows: &mut [Row]) {
    let candidates: Vec<usize> = (0..rows.len())
        .filter(|&i| rows[i].hardware && !rows[i].filter && rows[i].mac.iter().any(|b| *b != 0))
        .collect();
    let rank = |r: &Row| (r.description.contains("Hyper-V Network Adapter"), std::cmp::Reverse(r.index));
    for &i in &candidates {
        rows[i].mirror = candidates
            .iter()
            .any(|&j| j != i && rows[j].mac == rows[i].mac && rank(&rows[j]) > rank(&rows[i]));
    }
}

fn interface_rows() -> Vec<Row> {
    let mut table: *mut MIB_IF_TABLE2 = null_mut();
    // SAFETY: GetIfTable2 allocates the table, released with FreeMibTable.
    if unsafe { GetIfTable2(&mut table) } != NO_ERROR || table.is_null() {
        once!("the interface table cannot be read; traffic is reported as zero");
        return Vec::new();
    }
    let mut rows: Vec<Row> = unsafe {
        let n = (*table).NumEntries as usize;
        std::slice::from_raw_parts((*table).Table.as_ptr(), n).iter().map(row_of).collect()
    };
    unsafe { FreeMibTable(table.cast::<c_void>()) };
    mark_mirrors(&mut rows);
    rows
}

fn row_of(r: &MIB_IF_ROW2) -> Row {
    let flags = r.InterfaceAndOperStatusFlags._bitfield;
    let alias = from_wide(&r.Alias);
    let description = from_wide(&r.Description);
    Row {
        // SAFETY: NET_LUID_LH is a union over one u64.
        luid: unsafe { r.InterfaceLuid.Value },
        name: if alias.is_empty() { description.clone() } else { alias },
        description,
        if_type: r.Type,
        hardware: flags & 0x01 != 0,
        filter: flags & 0x02 != 0,
        up: r.OperStatus == 1,
        rx: r.InOctets,
        tx: r.OutOctets,
        index: r.InterfaceIndex,
        mac: r.PhysicalAddress[..(r.PhysicalAddressLength as usize).min(32)].to_vec(),
        mirror: false,
    }
}

/// Every interface with the rule's verdict, for `monitor-agent diag`.
pub(crate) fn interface_report(ifaces: &Ifaces) -> Vec<(Row, bool, bool)> {
    interface_rows()
        .into_iter()
        .map(|r| {
            let default = counted_by_default(&r);
            let counted = ifaces.counts(&r);
            (r, default, counted)
        })
        .collect()
}

impl Row {
    pub(crate) fn rx(&self) -> u64 {
        self.rx
    }

    pub(crate) fn is_hardware(&self) -> bool {
        self.hardware
    }

    pub(crate) fn describe(&self) -> String {
        format!(
            "type={:<3} hardware={} filter={} mirror={} up={} rx={} tx={} desc={:?}",
            self.if_type,
            u8::from(self.hardware),
            u8::from(self.filter),
            u8::from(self.mirror),
            u8::from(self.up),
            self.rx,
            self.tx,
            self.description
        )
    }
}

/// See `collect.rs`: the boot identifier plus an FNV-1a digest of the sorted
/// counted names, so a change of the set re-baselines rather than books an
/// adapter's lifetime bytes as traffic.
fn epoch<'a>(boot_id: &str, names: impl Iterator<Item = &'a str>) -> String {
    let mut names: Vec<&str> = names.collect();
    names.sort_unstable();
    let digest = names
        .join("\n")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{boot_id}/{digest:016x}")
}

// ---- the collector ----

#[derive(Default)]
pub struct Collector {
    ifaces: Ifaces,
    boot: String,
    cores: u32,
    prev_cpu: Option<(u64, u64)>,
    prev_net_at: Option<Instant>,
    /// Keyed by LUID: two rows may show one name while an adapter is renamed.
    prev_net: HashMap<u64, (u64, u64)>,
    load: Load,
}

impl Collector {
    pub fn new(ifaces: Ifaces) -> Self {
        Self { ifaces, boot: boot_id(), cores: cores(), load: Load::new(), ..Self::default() }
    }

    pub fn counted_ifaces(&self) -> Vec<String> {
        interface_rows().into_iter().filter(|r| self.ifaces.counts(r)).map(|r| r.name).collect()
    }

    /// Memory, swap and disk totals for the first hello, as on Linux.
    pub fn capacities(&self) -> [(&'static str, u64); 3] {
        [("mem_total", memory().0), ("swap_total", pagefile().0), ("disk_total", disk_usage().0)]
    }

    pub fn facts(&self) -> Facts {
        let (v4, v6) = addresses();
        let (version, os) = os_names();
        Facts {
            hostname: hostname(),
            os,
            kernel: version,
            arch: std::env::consts::ARCH.into(),
            virt: virtualization(),
            cpu_name: registry_string(
                r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
                "ProcessorNameString",
            )
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| "unknown".into()),
            cpu_cores: self.cores,
            agent_version: AGENT_VERSION.into(),
            ipv4: v4,
            ipv6: v6,
        }
    }

    pub fn collect(&mut self) -> Metrics {
        let (mem_total, mem_used) = memory();
        let (swap_total, swap_used) = pagefile();
        let (disk_total, disk_used) = disk_usage();
        let counted: Vec<Row> = interface_rows().into_iter().filter(|r| self.ifaces.counts(r)).collect();
        let (rx_total, tx_total) =
            counted.iter().fold((0u64, 0u64), |(a, b), r| (a.saturating_add(r.rx), b.saturating_add(r.tx)));
        let boot_id = epoch(&self.boot, counted.iter().map(|r| r.name.as_str()));
        let now = Instant::now();
        let (rx, tx) = self.net_rate(&counted, now);
        let cpu = self.cpu_percent();
        let load = self.load.sample(cpu, self.cores, now);
        let (tcp, udp) = conn_counts();
        Metrics {
            boot_id,
            iface: self.ifaces.spec.clone(),
            uptime: unsafe { GetTickCount64() } / 1000,
            cpu,
            load,
            mem_total,
            mem_used,
            swap_total,
            swap_used,
            disk_total,
            disk_used,
            net_rx_total: rx_total,
            net_tx_total: tx_total,
            net_rx: rx,
            net_tx: tx,
            tcp,
            udp,
            procs: proc_count(),
        }
    }

    fn cpu_percent(&mut self) -> f32 {
        let Some(now) = system_times() else {
            once!("GetSystemTimes failed; CPU usage is reported as zero");
            return 0.0;
        };
        let pct = self.prev_cpu.map_or(0.0, |prev| busy_percent(prev, now));
        self.prev_cpu = Some(now);
        pct
    }

    /// As on Linux: per interface present in both samples, so one joining or
    /// a counter restarting reads as nothing rather than a burst.
    fn net_rate(&mut self, counted: &[Row], now: Instant) -> (u64, u64) {
        let rate = match self.prev_net_at {
            Some(t) => {
                let secs = now.saturating_duration_since(t).as_secs_f64();
                let (rx, tx) = counted
                    .iter()
                    .filter_map(|r| {
                        let (prx, ptx) = self.prev_net.get(&r.luid)?;
                        Some((r.rx.saturating_sub(*prx), r.tx.saturating_sub(*ptx)))
                    })
                    .fold((0u64, 0u64), |(a, b), (r, t)| (a.saturating_add(r), b.saturating_add(t)));
                if secs <= 0.0 {
                    (0, 0)
                } else {
                    ((rx as f64 / secs) as u64, (tx as f64 / secs) as u64)
                }
            }
            None => (0, 0),
        };
        self.prev_net_at = Some(now);
        self.prev_net = counted.iter().map(|r| (r.luid, (r.rx, r.tx))).collect();
        rate
    }
}

// ---- load ----

/// Windows keeps no load average. This approximates Linux's: an exponentially
/// weighted average, over 1, 5 and 15 minutes, of the threads running (CPU busy
/// share times logical processors) plus those ready and waiting (the
/// `\System\Processor Queue Length` counter). Unlike Linux it leaves out
/// threads blocked on disk, and it starts from the current value rather than
/// from the machine's history.
#[derive(Default)]
struct Load {
    avg: [f32; 3],
    at: Option<Instant>,
    queue: Option<QueueCounter>,
}

const LOAD_WINDOWS: [f32; 3] = [60.0, 300.0, 900.0];

impl Load {
    fn new() -> Self {
        let queue = QueueCounter::open();
        if queue.is_none() {
            eprintln!("the processor queue counter is unavailable; load counts running threads only");
        }
        Self { queue, ..Self::default() }
    }

    fn sample(&mut self, cpu: f32, cores: u32, now: Instant) -> [f32; 3] {
        let queued = self.queue.as_mut().and_then(QueueCounter::read).unwrap_or(0.0);
        let demand = cpu / 100.0 * cores as f32 + queued;
        self.avg = ewma(self.avg, self.at.map(|t| now.saturating_duration_since(t).as_secs_f32()), demand);
        self.at = Some(now);
        self.avg
    }
}

fn ewma(avg: [f32; 3], elapsed: Option<f32>, value: f32) -> [f32; 3] {
    let Some(elapsed) = elapsed else { return [value; 3] };
    let mut out = avg;
    for (a, window) in out.iter_mut().zip(LOAD_WINDOWS) {
        *a += (value - *a) * (1.0 - (-elapsed / window).exp());
    }
    out
}

struct QueueCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl QueueCounter {
    fn open() -> Option<Self> {
        let mut query: PDH_HQUERY = null_mut();
        let mut counter: PDH_HCOUNTER = null_mut();
        let path = wide(r"\System\Processor Queue Length");
        // SAFETY: out-pointers to locals; the English name is locale-independent.
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
                return None;
            }
        }
        Some(Self { query, counter })
    }

    fn read(&mut self) -> Option<f32> {
        // SAFETY: handles from `open`, alive for the collector's lifetime.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let mut value: PDH_FMT_COUNTERVALUE = zeroed();
            if PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, null_mut(), &mut value) != 0 {
                return None;
            }
            Some(value.Anonymous.doubleValue as f32)
        }
    }
}

// ---- CPU, memory, pagefile, processes, sockets ----

fn filetime(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// `(total, idle)` in 100 ns units. Kernel time already includes idle time.
fn system_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: out-pointers to locals.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some((filetime(kernel).saturating_add(filetime(user)), filetime(idle)))
}

fn busy_percent(prev: (u64, u64), now: (u64, u64)) -> f32 {
    let (total, idle) = (now.0.saturating_sub(prev.0), now.1.saturating_sub(prev.1));
    if total == 0 {
        return 0.0;
    }
    (((total - idle.min(total)) as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
}

/// `(total, used)` of physical memory: total minus what Windows reports
/// available (standby cache counts as available, as MemAvailable does).
fn memory() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { zeroed() } };
    // SAFETY: dwLength set as required.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        once!("GlobalMemoryStatusEx failed; memory is reported as zero");
        return (0, 0);
    }
    (m.ullTotalPhys, m.ullTotalPhys.saturating_sub(m.ullAvailPhys))
}

/// SystemPageFileInformation; not named by windows-sys.
const SYSTEM_PAGE_FILE_INFORMATION: SYSTEM_INFORMATION_CLASS = 18;

/// `(total, used)` of the page files: their current sizes and the pages in
/// use, which is what Linux's SwapTotal and SwapTotal - SwapFree are. Not the
/// commit charge, which counts memory promised rather than written out.
fn pagefile() -> (u64, u64) {
    let mut buf = vec![0u64; 512];
    let mut len = 0u32;
    // SAFETY: the buffer is 4 KiB, 8-byte aligned; the kernel writes at most that.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PAGE_FILE_INFORMATION,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut len,
        )
    };
    if status < 0 {
        once!("page file information unavailable (NTSTATUS {status:#x}); swap is reported as zero");
        return (0, 0);
    }
    let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_ne_bytes()).collect();
    let (pages, used) = parse_pagefiles(&bytes[..(len as usize).min(bytes.len())]);
    let page = page_size();
    (pages.saturating_mul(page), used.saturating_mul(page))
}

/// Sums SYSTEM_PAGEFILE_INFORMATION entries: NextEntryOffset, TotalSize,
/// TotalInUse (in pages) are the first three u32 of each, chained by offset.
fn parse_pagefiles(bytes: &[u8]) -> (u64, u64) {
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
    let (mut total, mut used, mut at) = (0u64, 0u64, 0usize);
    while let (Some(next), Some(size), Some(in_use)) = (u32_at(at), u32_at(at + 4), u32_at(at + 8)) {
        total += u64::from(size);
        used += u64::from(in_use);
        if next == 0 {
            break;
        }
        at += next as usize;
    }
    (total, used)
}

fn page_size() -> u64 {
    let mut info: SYSTEM_INFO = unsafe { zeroed() };
    // SAFETY: out-pointer to a local.
    unsafe { GetSystemInfo(&mut info) };
    u64::from(info.dwPageSize.max(4096))
}

fn proc_count() -> u32 {
    let mut p =
        PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..unsafe { zeroed() } };
    // SAFETY: cb set as required.
    if unsafe { GetPerformanceInfo(&mut p, p.cb) } == 0 {
        once!("GetPerformanceInfo failed; process count is reported as zero");
        return 0;
    }
    p.ProcessCount
}

/// TCP: every socket in the v4 and v6 tables, listening and TIME_WAIT
/// included, which is what Linux's `inuse + tw` counts. UDP: the endpoints of
/// both families.
fn conn_counts() -> (u32, u32) {
    let tcp = [AF_INET, AF_INET6].into_iter().map(|af| tcp_rows(u32::from(af))).sum();
    let udp = [AF_INET, AF_INET6]
        .into_iter()
        .map(|af| {
            let mut s: MIB_UDPSTATS = unsafe { zeroed() };
            // SAFETY: out-pointer to a local.
            if unsafe { GetUdpStatisticsEx(&mut s, u32::from(af)) } == NO_ERROR {
                s.dwNumAddrs
            } else {
                0
            }
        })
        .sum();
    (tcp, udp)
}

fn tcp_rows(af: u32) -> u32 {
    let mut size = 0u32;
    for _ in 0..4 {
        let mut buf = vec![0u32; (size as usize).div_ceil(4).max(1)];
        // SAFETY: the buffer holds `size` bytes, 4-byte aligned; the first
        // u32 of the table is its row count.
        let rc = unsafe {
            GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, af, TCP_TABLE_OWNER_PID_ALL, 0)
        };
        match rc {
            NO_ERROR => return buf[0],
            ERROR_INSUFFICIENT_BUFFER => size += 4096,
            _ => break,
        }
    }
    once!("the TCP table cannot be read; tcp is reported as zero");
    0
}

// ---- disks ----

const DRIVE_FIXED: u32 = 3;

/// Fixed volumes that are mounted somewhere, each once whatever the number of
/// drive letters and folder mounts it has. Removable, optical, network and RAM
/// drives are left out, as Linux leaves out remote and pseudo filesystems;
/// unmounted system partitions (EFI, recovery) are not counted either.
/// A volume's first mount path, and its `(total, used)` or why it cannot be read.
type Volume = (String, Result<(u64, u64), std::io::Error>);

fn volumes() -> Vec<Volume> {
    let mut out = Vec::new();
    let mut name = [0u16; 64];
    // SAFETY: buffers are sized as passed; the handle is closed below.
    let find = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if find == INVALID_HANDLE_VALUE {
        once!("volumes cannot be enumerated; disk is reported as zero");
        return out;
    }
    loop {
        if unsafe { GetDriveTypeW(name.as_ptr()) } == DRIVE_FIXED {
            if let Some(path) = mount_path(&name) {
                let mut total = 0u64;
                let mut free = 0u64;
                let wpath = wide(&path);
                let ok =
                    unsafe { GetDiskFreeSpaceExW(wpath.as_ptr(), null_mut(), &mut total, &mut free) } != 0;
                let result = if ok {
                    Ok((total, total.saturating_sub(free)))
                } else {
                    Err(std::io::Error::last_os_error())
                };
                out.push((path, result));
            }
        }
        if unsafe { FindNextVolumeW(find, name.as_mut_ptr(), name.len() as u32) } == 0 {
            break;
        }
    }
    unsafe { FindVolumeClose(find) };
    out
}

/// The first place `volume` is mounted, `C:\` or a folder; `None` when it has none.
fn mount_path(volume: &[u16]) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = 0u32;
    // SAFETY: the buffer length is passed; on overflow the call fails.
    let ok = unsafe {
        GetVolumePathNamesForVolumeNameW(volume.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, &mut len)
    };
    if ok == 0 && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_MORE_DATA as i32) {
        buf = vec![0u16; len as usize];
        unsafe { GetVolumePathNamesForVolumeNameW(volume.as_ptr(), buf.as_mut_ptr(), len, &mut len) };
    }
    let first = from_wide(&buf);
    (!first.is_empty()).then_some(first)
}

fn disk_usage() -> (u64, u64) {
    volumes().into_iter().filter_map(|(_, r)| r.ok()).fold((0, 0), |(t, u), (vt, vu)| (t + vt, u + vu))
}

/// For `main.rs`'s startup report, under the Linux function's name: fixed
/// volumes this service cannot read, which the disk totals then leave out.
/// The argument (a Linux mount table `main.rs` read from `/proc`) is ignored.
pub fn unreadable_mounts(_: &str) -> Vec<(String, std::io::Error)> {
    volumes().into_iter().filter_map(|(p, r)| r.err().map(|e| (p, e))).collect()
}

/// No Windows equivalent: a service sees every volume. Kept for `main.rs`.
pub fn hidden_mounts(_: &str, _: &str) -> Vec<String> {
    Vec::new()
}

/// No Windows equivalent. Kept for `main.rs`.
pub fn shadowed_mounts(_: &str) -> Vec<String> {
    Vec::new()
}

// ---- system identity ----

fn hostname() -> String {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer length is passed.
    if unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, buf.as_mut_ptr(), &mut len) } != 0 {
        from_wide(&buf[..len as usize])
    } else {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "unknown".into())
    }
}

const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// `(kernel, os)`: `10.0.20348.2340`, and the product name with its release,
/// `Windows Server 2022 Datacenter 21H2`. ProductName still reads
/// "Windows 10" on Windows 11, which is told apart by its build number.
fn os_names() -> (String, String) {
    let mut v =
        OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..unsafe { zeroed() } };
    // SAFETY: the size field is set as required.
    let ok = unsafe { RtlGetVersion(&mut v) } >= 0;
    let ubr = registry_dword(CURRENT_VERSION, "UBR");
    let kernel = if ok {
        let base = format!("{}.{}.{}", v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber);
        ubr.map_or(base.clone(), |u| format!("{base}.{u}"))
    } else {
        "unknown".into()
    };
    let product = registry_string(CURRENT_VERSION, "ProductName").unwrap_or_else(|| "Windows".into());
    let release = registry_string(CURRENT_VERSION, "DisplayVersion");
    (kernel, os_name(&product, v.dwBuildNumber, release.as_deref()))
}

fn os_name(product: &str, build: u32, release: Option<&str>) -> String {
    let product = match product.strip_prefix("Windows 10") {
        Some(rest) if build >= 22000 => format!("Windows 11{rest}"),
        _ => product.to_owned(),
    };
    match release.filter(|r| !r.is_empty()) {
        Some(r) => format!("{product} {r}"),
        None => product,
    }
}

fn cores() -> u32 {
    // ALL_PROCESSOR_GROUPS: beyond 64 logical processors, and regardless of
    // this process's affinity.
    unsafe { GetActiveProcessorCount(0xffff) }.max(1)
}

/// SystemBootEnvironmentInformation: its first field is a GUID minted at each
/// boot, the counterpart of Linux's boot_id.
const SYSTEM_BOOT_ENVIRONMENT_INFORMATION: SYSTEM_INFORMATION_CLASS = 90;

#[repr(C)]
#[derive(Default)]
struct BootEnvironment {
    boot_identifier: GUID,
    firmware_type: u32,
    boot_flags: u64,
}

fn boot_id() -> String {
    let mut info = BootEnvironment::default();
    // SAFETY: the struct is passed with its size.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_BOOT_ENVIRONMENT_INFORMATION,
            (&mut info as *mut BootEnvironment).cast(),
            size_of::<BootEnvironment>() as u32,
            null_mut(),
        )
    };
    let _ = (info.firmware_type, info.boot_flags);
    match (status >= 0).then(|| guid_string(&info.boot_identifier)).flatten() {
        Some(id) => id,
        None => {
            // A boot time to the minute: the clock read and the uptime read
            // are taken together, and only a clock step of a minute between
            // two collector starts in one boot would change it.
            once!("the boot identifier is unavailable; using the boot time instead");
            let now =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let up = unsafe { GetTickCount64() } / 1000;
            format!("boot-{}", now.saturating_sub(up) / 60)
        }
    }
}

fn guid_string(g: &GUID) -> Option<String> {
    if g.data1 == 0 && g.data2 == 0 && g.data3 == 0 && g.data4 == [0; 8] {
        return None;
    }
    let d = g.data4;
    Some(format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    ))
}

/// The hypervisor beneath this system, `none` on bare metal, named as the
/// Linux agent names it. Windows containers are not this agent's target.
fn virtualization() -> String {
    let Some(sig) = cpuid_signature(0x4000_0000) else { return "none".into() };
    match signature_name(&sig) {
        Some("hyper-v") => microsoft_signature().into(),
        Some(name) => name.into(),
        None => "vm".into(),
    }
}

/// What a `Microsoft Hv` signature at 0x40000000 stands for, in order of
/// evidence:
/// 1. KVM and Xen, when they offer Hyper-V's interface to a Windows guest (as
///    clouds commonly do), put their own signature at leaf 0x40000100.
/// 2. Firmware strings that name a VM: Xen, the KVM clouds of AWS and Google,
///    and "Virtual Machine", Hyper-V's own guests. This includes a VM that
///    runs a hypervisor of its own (VBS, WSL2, Hyper-V), whose OS is then
///    that nested hypervisor's root partition, as on GitHub's Windows runners.
/// 3. Otherwise the root partition (leaf 0x40000003, EBX bit 0) is a Hyper-V
///    host or a bare machine running VBS: `none`.
/// 4. A guest of a hypervisor named by nothing else: `vm`.
fn microsoft_signature() -> &'static str {
    let beneath = cpuid_signature(0x4000_0100).and_then(|s| signature_name(&s));
    microsoft_meaning(beneath, root_partition(), firmware_hypervisor)
}

fn microsoft_meaning(
    beneath: Option<&'static str>,
    root: bool,
    firmware: impl FnOnce() -> Option<&'static str>,
) -> &'static str {
    if let Some(name) = beneath.filter(|n| *n != "hyper-v") {
        return name;
    }
    match firmware() {
        Some(name) => name,
        None if root => "none",
        None => "vm",
    }
}

fn max_hypervisor_leaf() -> u32 {
    std::arch::x86_64::__cpuid(0x4000_0000).eax
}

fn root_partition() -> bool {
    max_hypervisor_leaf() >= 0x4000_0003 && std::arch::x86_64::__cpuid(0x4000_0003).ebx & 1 != 0
}

/// The 12-byte vendor signature at hypervisor leaf `leaf`, `None` where CPUID
/// reports no hypervisor.
fn cpuid_signature(leaf: u32) -> Option<[u8; 12]> {
    use std::arch::x86_64::__cpuid;
    if __cpuid(1).ecx >> 31 == 0 {
        return None;
    }
    let regs = __cpuid(leaf);
    let mut sig = [0u8; 12];
    for (chunk, reg) in sig.chunks_mut(4).zip([regs.ebx, regs.ecx, regs.edx]) {
        chunk.copy_from_slice(&reg.to_le_bytes());
    }
    Some(sig)
}

/// The evidence behind `virt`, for `monitor-agent diag`.
pub(crate) fn virt_report() -> String {
    let shown = |leaf| {
        cpuid_signature(leaf).map_or_else(|| "-".into(), |s| String::from_utf8_lossy(&s).replace('\0', "\\0"))
    };
    let bios = r"HARDWARE\DESCRIPTION\System\BIOS";
    format!(
        "virt={} hypervisor_bit={} leaf_40000000={:?} max_leaf={:#x} leaf_40000100={:?} root_partition={} firmware={:?} / {:?}",
        virtualization(),
        u8::from(cpuid_signature(0x4000_0000).is_some()),
        shown(0x4000_0000),
        max_hypervisor_leaf(),
        shown(0x4000_0100),
        u8::from(root_partition()),
        registry_string(bios, "SystemManufacturer").unwrap_or_default(),
        registry_string(bios, "SystemProductName").unwrap_or_default(),
    )
}

fn signature_name(sig: &[u8; 12]) -> Option<&'static str> {
    Some(match sig {
        b"KVMKVMKVM\0\0\0" | b"Linux KVM Hv" => "kvm",
        b"TCGTCGTCGTCG" => "qemu",
        b"Microsoft Hv" => "hyper-v",
        b"VMwareVMware" => "vmware",
        b"VBoxVBoxVBox" => "virtualbox",
        b"XenVMMXenVMM" => "xen",
        b"bhyve bhyve " => "bhyve",
        _ => return None,
    })
}

/// The hypervisor a Microsoft-signature machine's firmware names, if any:
/// - Xen, and the KVM clouds of AWS and Google, may offer the Hyper-V
///   interface without the 0x40000100 leaf.
/// - "Virtual Machine" is Hyper-V's own guest.
/// - "VMware" covers a VMware VM whose Windows runs its own hypervisor (VBS,
///   Credential Guard, Hyper-V). CPUID then shows that nested hypervisor's
///   Microsoft signature from its root partition, and the firmware is the
///   only sign of VMware beneath it.
fn firmware_hypervisor() -> Option<&'static str> {
    let bios = r"HARDWARE\DESCRIPTION\System\BIOS";
    firmware_name(
        &registry_string(bios, "SystemManufacturer").unwrap_or_default(),
        &registry_string(bios, "SystemProductName").unwrap_or_default(),
    )
}

fn firmware_name(manufacturer: &str, product: &str) -> Option<&'static str> {
    let text = format!("{manufacturer} {product}").to_lowercase();
    [
        ("vmware", "vmware"),
        ("xen", "xen"),
        ("amazon", "kvm"),
        ("google", "kvm"),
        ("virtual machine", "hyper-v"),
    ]
    .into_iter()
    .find_map(|(needle, name)| text.contains(needle).then_some(name))
}

// ---- addresses ----

/// One address per family, chosen as on Linux: public first, then a stable v6
/// before a temporary or deprecated one. Read from GetAdaptersAddresses, whose
/// suffix origin and DAD state carry what /proc/net/if_inet6's flags do.
fn addresses() -> (String, String) {
    let mut held = Vec::new();
    let mut transient = Vec::new();
    for (name, ip, temporary) in unicast_addresses() {
        let link_local = match ip {
            IpAddr::V4(v4) => v4.is_link_local(),
            IpAddr::V6(v6) => v6.is_unicast_link_local(),
        };
        if link_local || ip.is_loopback() || !lends_address(&name, ip) {
            continue;
        }
        if let (true, IpAddr::V6(v6)) = (temporary, ip) {
            transient.push(v6);
        }
        held.push(ip);
    }
    pick(&held, &transient)
}

/// `(adapter name, address, temporary-or-not-preferred)` for adapters that are up.
fn unicast_addresses() -> Vec<(String, IpAddr, bool)> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    for _ in 0..4 {
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the buffer holds `size` bytes, 8-byte aligned; the list it
        // fills points only into itself and is read before it is dropped.
        let rc = unsafe { GetAdaptersAddresses(u32::from(AF_UNSPEC), flags, null(), first, &mut size) };
        if rc == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if rc != NO_ERROR {
            break;
        }
        let mut out = Vec::new();
        let mut a = first.cast_const();
        while !a.is_null() {
            let adapter = unsafe { &*a };
            if adapter.OperStatus == 1 && adapter.IfType != 24 {
                let name = unsafe { from_wide_ptr(adapter.FriendlyName) };
                let mut u = adapter.FirstUnicastAddress.cast_const();
                while !u.is_null() {
                    let unicast = unsafe { &*u };
                    if let Some(ip) = unsafe { sockaddr_ip(unicast.Address.lpSockaddr.cast_const().cast()) } {
                        let temporary = unicast.SuffixOrigin == IpSuffixOriginRandom
                            || unicast.DadState != IpDadStatePreferred;
                        out.push((name.clone(), ip, temporary));
                    }
                    u = unicast.Next;
                }
            }
            a = adapter.Next;
        }
        return out;
    }
    once!("adapter addresses cannot be read; no address is reported");
    Vec::new()
}

/// SAFETY: `sa` is null or points at a SOCKADDR_IN or SOCKADDR_IN6.
unsafe fn sockaddr_ip(sa: *const c_void) -> Option<IpAddr> {
    if sa.is_null() {
        return None;
    }
    let family = unsafe { *sa.cast::<u16>() };
    if family == AF_INET {
        let v4 = unsafe { &*sa.cast::<SOCKADDR_IN>() };
        Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(unsafe { v4.sin_addr.S_un.S_addr }))))
    } else if family == AF_INET6 {
        let v6 = unsafe { &*sa.cast::<SOCKADDR_IN6>() };
        Some(IpAddr::V6(Ipv6Addr::from(unsafe { v6.sin6_addr.u.Byte })))
    } else {
        None
    }
}

/// Names whose addresses are not the machine's own: tunnels, VPNs and the
/// private networks of local VMs and containers. A Hyper-V host's own address
/// does sit on a `vEthernet` adapter, so that word is not listed here.
const NOT_LENDING: &[&str] = &[
    "loopback",
    "teredo",
    "isatap",
    "6to4",
    "ip-https",
    "(wsl",
    "default switch",
    "docker",
    "virtualbox",
    "vmware network adapter",
    "tailscale",
    "zerotier",
    "tap-windows",
    "openvpn",
    "nordlynx",
    "wintun",
    "cloudflare warp",
];

/// As on Linux: WARP's shared 2606:4700::/32 is nobody's own address;
/// WireGuard lends a public v6 alone (a routed prefix through the tunnel).
fn lends_address(name: &str, ip: IpAddr) -> bool {
    if matches!(ip, IpAddr::V6(v6) if v6.segments()[..2] == [0x2606, 0x4700]) {
        return false;
    }
    let lower = name.to_lowercase();
    if lower.starts_with("wg") || lower.contains("wireguard") {
        return ip.is_ipv6() && is_public(ip);
    }
    !NOT_LENDING.iter().any(|w| lower.contains(w))
}

fn pick(held: &[IpAddr], transient: &[Ipv6Addr]) -> (String, String) {
    let best = |v6: bool| {
        held.iter()
            .filter(|ip| ip.is_ipv6() == v6)
            .min_by_key(|ip| (!is_public(**ip), matches!(ip, IpAddr::V6(a) if transient.contains(a))))
            .map_or_else(String::new, ToString::to_string)
    };
    (best(false), best(true))
}

/// Identical to `collect.rs`; the hub applies the same ranges.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || a == 0
                || a >= 224
                || (a == 100 && b & 0xc0 == 64)
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && b & 0xfe == 18))
        }
        IpAddr::V6(v6) => v6.segments()[0] & 0xe000 == 0x2000,
    }
}

// ---- registry ----

fn open_key(path: &str) -> Option<HKEY> {
    let path = wide(path);
    let mut key: HKEY = null_mut();
    // SAFETY: out-pointer to a local; closed by the callers.
    (unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) } == NO_ERROR)
        .then_some(key)
}

fn registry_string(path: &str, value: &str) -> Option<String> {
    let key = open_key(path)?;
    let name = wide(value);
    let mut buf = [0u16; 512];
    let mut bytes = (buf.len() * 2) as u32;
    let mut kind = 0u32;
    // SAFETY: the byte length of the buffer is passed.
    let rc = unsafe {
        RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, buf.as_mut_ptr().cast(), &mut bytes)
    };
    unsafe { RegCloseKey(key) };
    (rc == NO_ERROR && kind == REG_SZ).then(|| from_wide(&buf[..(bytes as usize / 2).min(buf.len())]))
}

fn registry_dword(path: &str, value: &str) -> Option<u32> {
    let key = open_key(path)?;
    let name = wide(value);
    let mut data = 0u32;
    let mut bytes = 4u32;
    let mut kind = 0u32;
    // SAFETY: a 4-byte buffer for a REG_DWORD.
    let rc = unsafe {
        RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, (&mut data as *mut u32).cast(), &mut bytes)
    };
    unsafe { RegCloseKey(key) };
    (rc == NO_ERROR && kind == REG_DWORD).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, if_type: u32, hardware: bool, filter: bool) -> Row {
        Row { name: name.into(), if_type, hardware, filter, ..Row::default() }
    }

    /// The wire structs must match the Linux agent's field for field.
    #[test]
    fn wire_structs_match_the_linux_agent() {
        fn fields(src: &str, name: &str) -> Vec<String> {
            let start = src.find(&format!("pub struct {name} {{")).expect("struct present");
            let body = &src[start..start + src[start..].find("\n}").expect("struct end")];
            body.lines()
                .filter_map(|l| l.trim().strip_prefix("pub ")?.split_once(':').map(|(f, _)| f.to_owned()))
                .filter(|f| !f.starts_with("struct"))
                .collect()
        }
        let linux = include_str!("../collect.rs");
        let windows = include_str!("collect.rs");
        for name in ["Facts", "Metrics"] {
            assert_eq!(fields(windows, name), fields(linux, name), "{name}");
        }
    }

    #[test]
    fn default_rule_counts_each_byte_once() {
        assert!(counted_by_default(&row("Ethernet", 6, true, false)), "a VM's or server's NIC");
        assert!(counted_by_default(&row("以太网", 6, true, false)));
        assert!(!counted_by_default(&row(
            "Ethernet-WFP Native MAC Layer LightWeight Filter-0000",
            6,
            true,
            true
        )));
        assert!(!counted_by_default(&row("Ethernet-QoS Packet Scheduler-0000", 6, false, true)));
        assert!(!counted_by_default(&row("Loopback Pseudo-Interface 1", 24, false, false)));
        assert!(!counted_by_default(&row("vEthernet (WSL)", 6, false, false)));
        assert!(!counted_by_default(&row("Teredo Tunneling Pseudo-Interface", 131, false, false)));
        assert!(!counted_by_default(&row("wg0", 53, false, false)), "Wintun");
        let mut tap = row("Local Area Connection", 6, true, false);
        tap.description = "TAP-Windows Adapter V9".into();
        assert!(!counted_by_default(&tap), "a VPN adapter, named by its description");
    }

    #[test]
    fn a_virtual_function_bonded_under_a_synthetic_adapter_counts_once() {
        let nic = |name: &str, desc: &str, index, mac: u8| Row {
            name: name.into(),
            description: desc.into(),
            if_type: 6,
            hardware: true,
            index,
            mac: vec![0, 0x0d, 0x3a, 0, 0, mac],
            ..Row::default()
        };
        // As on the Azure runner: the VF has the higher-numbered alias but may
        // have either index.
        let mut rows = vec![
            nic("Ethernet 5", "Mellanox ConnectX-5 Ex Virtual Adapter", 3, 1),
            nic("Ethernet 4", "Microsoft Hyper-V Network Adapter #4", 9, 1),
            nic("Ethernet 6", "Intel(R) Ethernet", 4, 2),
            nic("Ethernet 7", "Intel(R) Ethernet", 5, 2),
            nic("Ethernet 8", "Some NIC", 6, 3),
        ];
        mark_mirrors(&mut rows);
        let counted: Vec<&str> =
            rows.iter().filter(|r| counted_by_default(r)).map(|r| r.name.as_str()).collect();
        assert_eq!(counted, ["Ethernet 4", "Ethernet 6", "Ethernet 8"]);
        assert!(Ifaces::parse("Ethernet 5").unwrap().counts(&rows[0]), "an explicit choice still counts it");
    }

    #[test]
    fn iface_selection_overrides_and_excludes() {
        let wsl = row("vEthernet (WSL)", 6, false, false);
        let eth = row("Ethernet", 6, true, false);
        assert!(Ifaces::parse("vEthernet (WSL)").unwrap().counts(&wsl), "listed is counted");
        assert!(!Ifaces::parse("vEthernet (WSL)").unwrap().counts(&eth), "only the list");
        assert!(!Ifaces::parse("-Ethernet").unwrap().counts(&eth), "excluded");
        assert!(!Ifaces::parse("Ethernet,-Ethernet").unwrap().counts(&eth), "exclusion wins");
        let ifaces = Ifaces::parse(" 以太网 , -vEthernet (WSL) ,").unwrap();
        assert_eq!(ifaces.spec, "以太网,-vEthernet (WSL)");
        for bad in ["-", "--x", "a\nb", "a\tb"] {
            assert!(Ifaces::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Ifaces::parse("").unwrap().spec.is_empty());
    }

    #[test]
    fn rates_skip_joining_and_restarted_counters() {
        let t = Instant::now();
        let mut c = Collector::default();
        let r = |luid, rx, tx| Row { luid, rx, tx, ..Row::default() };
        c.net_rate(&[r(1, 100, 200)], t);
        assert_eq!(
            c.net_rate(&[r(1, 150, 270), r(2, 900, 900)], t + std::time::Duration::from_secs(1)),
            (50, 70)
        );
        assert_eq!(c.net_rate(&[r(1, 5, 10)], t + std::time::Duration::from_secs(2)), (0, 0));
    }

    #[test]
    fn epoch_follows_the_sorted_set() {
        let e = |n: &[&str]| epoch("b", n.iter().copied());
        assert_eq!(e(&["Wi-Fi", "Ethernet"]), e(&["Ethernet", "Wi-Fi"]));
        assert_ne!(e(&["Ethernet"]), e(&["Ethernet", "Wi-Fi"]));
    }

    #[test]
    fn cpu_and_load_arithmetic() {
        assert_eq!(busy_percent((1000, 900), (1200, 950)), 75.0);
        assert_eq!(busy_percent((1000, 900), (1000, 900)), 0.0);
        assert_eq!(ewma([0.0; 3], None, 2.0), [2.0; 3], "starts at the current demand");
        let after = ewma([0.0; 3], Some(60.0), 1.0);
        assert!((after[0] - 0.632).abs() < 0.01 && after[1] < after[0] && after[2] < after[1], "{after:?}");
    }

    #[test]
    fn pagefile_entries_are_summed() {
        let entry = |next: u32, size: u32, used: u32| {
            let mut e = vec![0u8; 32];
            e[..4].copy_from_slice(&next.to_ne_bytes());
            e[4..8].copy_from_slice(&size.to_ne_bytes());
            e[8..12].copy_from_slice(&used.to_ne_bytes());
            e
        };
        let mut two = entry(32, 1000, 10);
        two.extend(entry(0, 500, 5));
        assert_eq!(parse_pagefiles(&two), (1500, 15));
        assert_eq!(parse_pagefiles(&[]), (0, 0), "no page file");
    }

    #[test]
    fn os_names_tell_windows_11_apart() {
        assert_eq!(os_name("Windows 10 Pro", 22631, Some("23H2")), "Windows 11 Pro 23H2");
        assert_eq!(os_name("Windows 10 Pro", 19045, Some("22H2")), "Windows 10 Pro 22H2");
        assert_eq!(
            os_name("Windows Server 2022 Datacenter", 20348, Some("21H2")),
            "Windows Server 2022 Datacenter 21H2"
        );
        assert_eq!(os_name("Windows Server 2016 Standard", 14393, None), "Windows Server 2016 Standard");
    }

    #[test]
    fn addresses_follow_the_linux_rules() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(lends_address("wg0", ip("2001:db8::2")) && !lends_address("wg0", ip("10.0.0.2")));
        assert!(!lends_address("Ethernet", ip("2606:4700:110::1")), "WARP");
        assert!(!lends_address("vEthernet (WSL (Hyper-V firewall))", ip("172.20.0.1")));
        assert!(lends_address("vEthernet (External)", ip("203.0.113.5")), "a Hyper-V host's own address");
        let v6 = |s: &str| s.parse::<Ipv6Addr>().unwrap();
        let held = [ip("10.0.0.2"), ip("203.0.113.5"), ip("2001:db8::99"), ip("2001:db8::1")];
        assert_eq!(pick(&held, &[v6("2001:db8::99")]), ("203.0.113.5".into(), "2001:db8::1".into()));
    }

    #[test]
    fn a_microsoft_signature_is_resolved_from_evidence() {
        // KVM or Xen offering Hyper-V's interface: their own leaf at 0x40000100 wins.
        assert_eq!(microsoft_meaning(Some("kvm"), true, || None), "kvm");
        assert_eq!(microsoft_meaning(Some("xen"), false, || None), "xen");
        // Firmware naming a VM, also where the OS is a nested root partition
        // (the GitHub runner: Azure VM with VBS on).
        assert_eq!(microsoft_meaning(None, true, || Some("hyper-v")), "hyper-v");
        assert_eq!(microsoft_meaning(None, false, || Some("kvm")), "kvm");
        // Nothing names a VM: a root partition is bare metal, a guest is some VM.
        assert_eq!(microsoft_meaning(None, true, || None), "none");
        assert_eq!(microsoft_meaning(None, false, || None), "vm");
        assert_eq!(microsoft_meaning(Some("hyper-v"), false, || None), "vm");
    }

    /// Regression: a VMware VM with VBS on read as bare metal (virt=none).
    #[test]
    fn firmware_names_the_vm_beneath_a_nested_hypervisor() {
        // VMware's SMBIOS: "VMware, Inc." with "VMware Virtual Platform" or
        // "VMware<hw version>,1".
        for product in ["VMware Virtual Platform", "VMware7,1", "VMware20,1"] {
            assert_eq!(firmware_name("VMware, Inc.", product), Some("vmware"), "{product}");
            let fw = firmware_name("VMware, Inc.", product);
            assert_eq!(microsoft_meaning(None, true, || fw), "vmware", "nested root partition");
        }
        // The GitHub runner, as its diag reports it.
        assert_eq!(firmware_name("Microsoft Corporation", "Virtual Machine"), Some("hyper-v"));
        assert_eq!(firmware_name("Xen", "HVM domU"), Some("xen"));
        assert_eq!(firmware_name("Amazon EC2", "t3.micro"), Some("kvm"));
        assert_eq!(firmware_name("Dell Inc.", "PowerEdge R650"), None, "a physical server stays none");
    }

    #[test]
    fn cpuid_names_match_the_linux_agent() {
        assert_eq!(signature_name(b"KVMKVMKVM\0\0\0"), Some("kvm"));
        assert_eq!(signature_name(b"Microsoft Hv"), Some("hyper-v"));
        assert_eq!(signature_name(b"GenuineIntel"), None);
    }

    /// On the machine running the tests (a CI runner is a Hyper-V guest):
    /// every metric readable, and the interface table as the rules see it.
    #[test]
    fn live_collection_reads_every_metric() {
        let mut c = Collector::new(Ifaces::default());
        let facts = c.facts();
        let first = c.collect();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let m = c.collect();
        println!("facts: {}", serde_json::to_string(&facts).unwrap());
        println!("metrics: {}", serde_json::to_string(&m).unwrap());
        for (row, default, counted) in interface_report(&Ifaces::default()) {
            println!(
                "iface {:<60} default={} counted={} {}",
                row.name,
                u8::from(default),
                u8::from(counted),
                row.describe()
            );
        }
        assert!(facts.os.starts_with("Windows") && facts.kernel.starts_with("10.0."), "{}", facts.os);
        assert!(facts.cpu_cores > 0 && facts.cpu_name != "unknown" && !facts.hostname.is_empty());
        // Every logical processor, in every group and socket: Windows' own count.
        if let Some(n) = std::env::var("NUMBER_OF_PROCESSORS").ok().and_then(|n| n.parse::<u32>().ok()) {
            assert_eq!(facts.cpu_cores, n, "logical processors");
        }
        println!("{}", virt_report());
        assert_eq!(facts.virt, "hyper-v", "a GitHub runner is an Azure Hyper-V guest");
        assert_eq!(facts.agent_version, AGENT_VERSION);
        assert!(m.mem_total > 0 && m.mem_used > 0 && m.mem_used < m.mem_total);
        assert!(m.disk_total > 0 && m.disk_used > 0 && m.disk_used <= m.disk_total);
        assert!(m.uptime > 0 && m.procs > 10 && m.tcp > 0);
        assert!(m.swap_used <= m.swap_total);
        assert!(!c.counted_ifaces().is_empty(), "a CI runner has a NIC to count");
        assert!(m.net_rx_total > 0, "and it has received bytes");
        assert_eq!(m.boot_id.split('/').next(), first.boot_id.split('/').next(), "stable within a boot");
        assert!(!m.boot_id.starts_with("boot-"), "the kernel's boot GUID is readable");
    }
}
