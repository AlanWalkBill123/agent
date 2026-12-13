//! Windows entry point (enhanced fork): command dispatch, the Windows Service
//! runtime around the shared `crate::run` loop, and the service log.
//!
//! The protocol, TLS, authentication, reconnection, reporting and probing are
//! all `main.rs`'s, unchanged. This module only decides where the arguments
//! come from (the command line, or the protected config file when started by
//! the Service Control Manager) and how the loop is stopped.

mod service;

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Foundation::{ERROR_FAILED_SERVICE_CONTROLLER_CONNECT, NO_ERROR};
use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW, SERVICE_ACCEPT_SHUTDOWN,
    SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
    SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

use crate::{collect, Args};

// Upstream's dependencies that only its Linux collector uses (`src/collect.rs`).
// Upstream denies unused dependencies (Cargo.toml, `[lints.cargo]`, from
// v1.3.1); naming them here keeps the Windows build within that rule without
// editing upstream's dependency list. Nothing of either is linked in.
use if_addrs as _;
use rustix as _;

/// The version this build reports to the hub: the upstream agent it is based
/// on, then the Windows build's own revision. Digits and dots only, so the
/// hub's version comparison orders it (`1.3.0.1` after `1.3.0`, before
/// `1.3.1`). Cargo.toml keeps upstream's SemVer.
pub const WINDOWS_REVISION: &str = "1";
pub const AGENT_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", "1");

pub const SERVICE_NAME: &str = "monitor-agent";

pub fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("service") => service_dispatch(),
        Some("install") => service::install(&args.collect::<Vec<_>>()),
        Some("uninstall") => service::uninstall(),
        Some("start") => service::start(),
        Some("stop") => service::stop(),
        Some("status") => service::status(),
        Some("version" | "--version" | "-V") => {
            println!(
                "monitor-agent {AGENT_VERSION} (windows build {WINDOWS_REVISION} of upstream agent {})",
                env!("CARGO_PKG_VERSION")
            );
            Ok(())
        }
        Some("diag") => diagnostics(&args.collect::<Vec<_>>()),
        // Enhanced fork (Phase 11): one exposure collection, printed.
        Some("exposure-check") => crate::exposure::check(),
        Some("help" | "-h" | "--help") | None => {
            usage();
            Ok(())
        }
        // Anything else is the upstream command line: run in the foreground.
        Some(_) => foreground(crate::parse_args()?),
    }
}

fn usage() {
    println!(
        "monitor-agent {AGENT_VERSION} for Windows\n\n\
         Run as a Windows Service (from an elevated PowerShell):\n  \
           monitor-agent.exe install --server <url> [--interval <secs>] [--iface <list>] [--insecure]\n                        \
           [--exposure on|off]  collect listening ports for the hub (off by default)\n                        \
           the token is read from the MONITOR_TOKEN environment variable, or --token\n  \
           monitor-agent.exe install          upgrade or repair, keeping the saved configuration\n  \
           monitor-agent.exe start | stop | status | uninstall\n\n\
         Run in the foreground:\n  \
           monitor-agent.exe --server <url> --token <token> [--interval <secs>] [--iface <list>]\n\n\
         Inspect:\n  \
           monitor-agent.exe version\n  \
           monitor-agent.exe diag [--iface <list>]   what would be reported, and which adapters count\n  \
           monitor-agent.exe exposure-check          the listening ports collection would report\n"
    );
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().context("starting the runtime")
}

fn foreground(args: Args) -> Result<()> {
    runtime()?.block_on(crate::run(args))
}

/// `monitor-agent diag`: one sample of everything the agent would report, and
/// every adapter with the default rule's and the effective verdict. For
/// checking a machine before installing, and for acceptance testing.
fn diagnostics(args: &[String]) -> Result<()> {
    let mut spec = String::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--iface" => spec = it.next().cloned().unwrap_or_default(),
            other => bail!("diag: unknown argument {other}"),
        }
    }
    let ifaces = collect::Ifaces::parse(&spec).map_err(anyhow::Error::msg)?;
    let report: Vec<_> =
        collect::interface_report(&collect::Ifaces::parse(&spec).map_err(anyhow::Error::msg)?);
    let mut collector = collect::Collector::new(ifaces);
    let facts = collector.facts();
    collector.collect();
    std::thread::sleep(Duration::from_secs(1));
    let metrics = collector.collect();
    println!("facts   {}", serde_json::to_string_pretty(&facts)?);
    println!("metrics {}", serde_json::to_string_pretty(&metrics)?);
    println!("capacities {:?}", collector.capacities());
    println!("\nadapters (default = counted by the built-in rule, counted = with --iface applied):");
    // Bytes received as counted, and as two simpler rules would count them:
    // every adapter, and every hardware adapter. CI compares these against a
    // download of known size.
    let sum = |keep: &dyn Fn(&collect::Row, bool, bool) -> bool| -> u64 {
        report.iter().filter(|(r, d, c)| keep(r, *d, *c)).map(|(r, ..)| r.rx()).sum()
    };
    println!(
        "rx_bytes counted={} all_adapters={} hardware_adapters={}",
        sum(&|_, _, c| c),
        sum(&|_, _, _| true),
        sum(&|r, _, _| r.is_hardware())
    );
    for (row, default, counted) in report {
        println!(
            "  default={} counted={}  {:<48} {}",
            u8::from(default),
            u8::from(counted),
            row.name,
            row.describe()
        );
    }
    println!("{}", collect::virt_report());
    for (path, e) in collect::unreadable_mounts("") {
        println!("unreadable volume {path}: {e}");
    }
    Ok(())
}

// ---- the service ----

static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static STOP: OnceLock<tokio::sync::Notify> = OnceLock::new();

fn stop_signal() -> &'static tokio::sync::Notify {
    STOP.get_or_init(tokio::sync::Notify::new)
}

fn service_dispatch() -> Result<()> {
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
    ];
    // SAFETY: the table and the name outlive the call, which returns only
    // once the service has stopped.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT as i32) {
            bail!("`service` is for the Service Control Manager; use `install`, or run with --server and --token");
        }
        return Err(e).context("connecting to the Service Control Manager");
    }
    Ok(())
}

fn report(state: u32, exit: u32, wait_ms: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_ms,
    };
    // SAFETY: the handle was registered in service_main and stays valid
    // until the process exits.
    unsafe { SetServiceStatus(STATUS.load(Ordering::SeqCst) as SERVICE_STATUS_HANDLE, &status) };
}

unsafe extern "system" fn control(
    code: u32,
    _: u32,
    _: *mut core::ffi::c_void,
    _: *mut core::ffi::c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, NO_ERROR, 10_000);
            stop_signal().notify_one();
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        // ERROR_CALL_NOT_IMPLEMENTED
        _ => 120,
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let name = wide(SERVICE_NAME);
    // SAFETY: a static callback; the name is copied by the call.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null()) };
    if handle.is_null() {
        return;
    }
    STATUS.store(handle, Ordering::SeqCst);
    report(SERVICE_START_PENDING, NO_ERROR, 10_000);
    if let Err(e) = start_log(&service::log_path()) {
        // Nowhere to write it; the Event Log records the exit code.
        let _ = e;
    }
    let exit = match service_run() {
        Ok(()) => NO_ERROR,
        Err(e) => {
            eprintln!("service stopped: {e:#}");
            // ERROR_BAD_CONFIGURATION: a non-crash failure, which the
            // recovery actions set at install restart after a pause.
            1610
        }
    };
    // Lets the log thread write the last lines before the process ends.
    std::thread::sleep(Duration::from_millis(200));
    report(SERVICE_STOPPED, exit, 0);
}

fn service_run() -> Result<()> {
    let config = service::Config::load()?;
    let args = config.args()?;
    eprintln!("monitor-agent {AGENT_VERSION} starting as a service, reporting to {}", args.server);
    let rt = runtime()?;
    report(SERVICE_RUNNING, NO_ERROR, 0);
    rt.block_on(async {
        tokio::select! {
            r = crate::run(args) => r,
            () = stop_signal().notified() => {
                eprintln!("stop requested; closing the connection");
                Ok(())
            }
        }
    })
}

// ---- the log ----

/// Above this the log is moved to `agent.log.1`, replacing the previous one,
/// so the two never take more than twice this.
const LOG_LIMIT: u64 = 1024 * 1024;

/// Points this process's standard error at a pipe whose reader timestamps
/// each line into `path`, rotating it by size. `main.rs` logs with
/// `eprintln!`, which on Windows looks up the standard handle on every write,
/// so its lines arrive here unchanged.
fn start_log(path: &Path) -> Result<()> {
    let (reader, writer) = std::io::pipe().context("creating the log pipe")?;
    let path = path.to_owned();
    let mut file = open_log(&path)?;
    std::thread::Builder::new().name("log".into()).spawn(move || {
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            if file.metadata().map(|m| m.len()).unwrap_or(0) > LOG_LIMIT {
                let old = path.with_extension("log.1");
                drop(file);
                let _ = std::fs::rename(&path, &old);
                match open_log(&path) {
                    Ok(f) => file = f,
                    Err(_) => return,
                }
            }
            let _ = writeln!(file, "{} {line}", timestamp(SystemTime::now()));
        }
    })?;
    // SAFETY: the write end stays open for the life of the process.
    unsafe { SetStdHandle(STD_ERROR_HANDLE, writer.as_raw_handle()) };
    std::mem::forget(writer);
    Ok(())
}

fn open_log(path: &Path) -> Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

/// RFC 3339 in UTC, to the second.
fn timestamp(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ---- small helpers shared with collect.rs and service.rs ----

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// Up to the first NUL.
pub fn from_wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}

/// SAFETY: `p` is null or a NUL-terminated UTF-16 string.
pub unsafe fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

pub fn program_dir() -> PathBuf {
    let base = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(base).join("Monitor Agent")
}

pub fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into()))
        .join(SERVICE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_digits_and_dots() {
        assert!(AGENT_VERSION.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
        assert_eq!(AGENT_VERSION, format!("{}.{}", env!("CARGO_PKG_VERSION"), WINDOWS_REVISION));
    }

    #[test]
    fn timestamps_are_utc_rfc3339() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_798_765_432)), "2027-01-01T01:03:52Z");
        assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn wide_strings_round_trip() {
        assert_eq!(from_wide(&wide("以太网 2")), "以太网 2");
        assert_eq!(unsafe { from_wide_ptr(wide("Ethernet").as_ptr()) }, "Ethernet");
    }
}
