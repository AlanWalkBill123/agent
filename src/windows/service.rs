//! Installing and managing the Windows Service (enhanced fork).
//!
//! Layout and permissions:
//! - `%ProgramFiles%\Monitor Agent\monitor-agent.exe`. The directory is
//!   writable only by SYSTEM and Administrators, so no other user can replace
//!   the executable or plant a DLL beside it.
//! - `%ProgramData%\monitor-agent\config\agent.env` holds the hub URL and
//!   token. Only SYSTEM, Administrators and the service's own SID
//!   (`NT SERVICE\monitor-agent`) can read it, and the service cannot change it.
//! - `%ProgramData%\monitor-agent\logs\` is where the service writes its log.
//!   Ordinary users have no access.
//!
//! The service runs as LocalService. It has a service SID, and its privileges
//! are trimmed to SeChangeNotifyPrivilege. Its command line is a quoted path
//! plus `service`, and carries no token. It starts with Windows and is
//! restarted after 5, 30 and 60 s if it fails.
//!
//! All of this goes through Win32 APIs, with no `sc.exe` or `icacls.exe`, so
//! nothing depends on PATH or on localized output.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_EXISTS, ERROR_SERVICE_NOT_ACTIVE, HLOCAL,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    LookupAccountNameW, WinBuiltinAdministratorsSid, ACL, DACL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_MAX_SID_SIZE,
};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT, MOVEFILE_REPLACE_EXISTING,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW,
    DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatusEx, StartServiceW,
    QUERY_SERVICE_CONFIGW, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_ALL_ACCESS,
    SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, SERVICE_CONFIG_SERVICE_SID_INFO, SERVICE_CONTROL_STOP,
    SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_FAILURE_ACTIONS_FLAG,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_RUNNING,
    SERVICE_SID_INFO, SERVICE_SID_TYPE_UNRESTRICTED, SERVICE_START, SERVICE_STATUS, SERVICE_STATUS_PROCESS,
    SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
};

use super::{data_dir, from_wide_ptr, program_dir, wide, wide_path, AGENT_VERSION, SERVICE_NAME};
use crate::{collect, Args};

const DISPLAY_NAME: &str = "Monitor Agent";
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";
const EXE: &str = "monitor-agent.exe";

fn config_dir() -> PathBuf {
    data_dir().join("config")
}

fn config_path() -> PathBuf {
    config_dir().join("agent.env")
}

fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn log_path() -> PathBuf {
    log_dir().join("agent.log")
}

fn installed_exe() -> PathBuf {
    program_dir().join(EXE)
}

// ---- configuration ----

/// What `agent.env` holds: the agent's own command-line options, as
/// `MONITOR_*` lines like the Linux unit's environment file.
#[derive(Default, Debug, PartialEq)]
pub struct Config {
    server: String,
    token: String,
    interval: u64,
    iface: String,
    insecure: bool,
    /// Enhanced fork (Phase 11): exposure collection, set only here by an
    /// Administrator (`install --exposure on|off`), never by the hub.
    exposure: bool,
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_path();
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text)
    }

    fn parse(text: &str) -> Result<Self> {
        let mut c = Self { interval: 1, ..Self::default() };
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (key, value) = line.split_once('=').ok_or_else(|| anyhow!("malformed line in agent.env"))?;
            match key.trim() {
                "MONITOR_SERVER" => c.server = value.trim().into(),
                "MONITOR_TOKEN" => c.token = value.trim().into(),
                "MONITOR_INTERVAL" => c.interval = value.trim().parse().context("MONITOR_INTERVAL")?,
                "MONITOR_IFACE" => c.iface = value.trim().into(),
                "MONITOR_INSECURE" => c.insecure = value.trim() == "1",
                "MONITOR_EXPOSURE" => c.exposure = value.trim() == "1",
                // Unknown keys are left for a later version to read.
                _ => {}
            }
        }
        Ok(c)
    }

    fn render(&self) -> String {
        format!(
            "# Monitor Agent configuration, written by `monitor-agent.exe install`.\r\n\
             # Readable only by SYSTEM, Administrators and the monitor-agent service.\r\n\
             MONITOR_SERVER={}\r\nMONITOR_TOKEN={}\r\nMONITOR_INTERVAL={}\r\nMONITOR_IFACE={}\r\nMONITOR_INSECURE={}\r\nMONITOR_EXPOSURE={}\r\n",
            self.server,
            self.token,
            self.interval,
            self.iface,
            u8::from(self.insecure),
            u8::from(self.exposure)
        )
    }

    /// The upstream argument struct, checked as the upstream command line
    /// checks it.
    pub fn args(&self) -> Result<Args> {
        self.validate()?;
        Ok(Args {
            server: self.server.clone(),
            token: self.token.clone(),
            interval: self.interval.clamp(1, 3600),
            ifaces: collect::Ifaces::parse(&self.iface).map_err(anyhow::Error::msg)?,
            insecure: self.insecure,
            exposure: self.exposure,
        })
    }

    fn validate(&self) -> Result<()> {
        if self.server.is_empty() {
            bail!("no hub URL configured (--server)");
        }
        crate::ws_url(&self.server, self.insecure).context("--server")?;
        if self.token.is_empty()
            || self.token.len() > 256
            || !self.token.bytes().all(|b| b.is_ascii_graphic())
        {
            bail!("the node token is missing or malformed (set MONITOR_TOKEN, or --token)");
        }
        for (name, v) in [("--server", &self.server), ("--iface", &self.iface)] {
            if v.chars().any(char::is_control) {
                bail!("{name} contains a control character");
            }
        }
        collect::Ifaces::parse(&self.iface).map_err(anyhow::Error::msg)?;
        Ok(())
    }

    /// The token as `status` shows it: enough to tell two apart, not to use.
    fn masked_token(&self) -> String {
        match self.token.get(..6) {
            Some(head) if self.token.len() > 12 => format!("{head}… ({} characters)", self.token.len()),
            _ => "(set)".into(),
        }
    }
}

/// Applies `install`'s options over the saved configuration, if any. The token
/// comes from MONITOR_TOKEN in preference to the command line, where process
/// auditing and other administrators' process listings could record it.
fn merged_config(args: &[String], saved: Option<Config>) -> Result<Config> {
    let mut c = saved.unwrap_or(Config { interval: 1, ..Config::default() });
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| anyhow!("{a} needs a value"));
        match a.as_str() {
            "--server" => c.server = value()?,
            "--token" => c.token = value()?,
            "--interval" => c.interval = value()?.parse().context("--interval")?,
            "--iface" => c.iface = value()?,
            "--insecure" => c.insecure = true,
            "--exposure" => {
                c.exposure = match value()?.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => bail!("--exposure takes on or off"),
                }
            }
            other => bail!("install: unknown argument {other}"),
        }
    }
    if let Ok(token) = std::env::var("MONITOR_TOKEN") {
        if !token.is_empty() {
            c.token = token;
        }
    }
    c.server = c.server.trim_end_matches('/').to_owned();
    c.validate()?;
    Ok(c)
}

// ---- install / upgrade / repair ----

pub fn install(args: &[String]) -> Result<()> {
    require_admin()?;
    let saved = Config::load().ok();
    let upgrading = saved.is_some();
    let config = merged_config(args, saved)?;

    let dir = program_dir();
    let target = installed_exe();
    secure_dir(&dir, PROGRAM_SDDL)?;

    let scm = Scm::open(SC_MANAGER_ALL_ACCESS)?;
    let existing = scm.service(SERVICE_ALL_ACCESS).ok();
    if let Some(s) = &existing {
        s.stop_and_wait()?;
    }

    // The new executable is copied in beside the old one, then swapped by
    // rename: a half-written file never sits under the service's path, and the
    // previous one stays as .old should the new one fail to start.
    let me = std::env::current_exe().context("locating this executable")?;
    let replaced = !same_file(&me, &target);
    if replaced {
        let staged = dir.join(format!("{EXE}.new"));
        let _ = std::fs::remove_file(&staged);
        std::fs::copy(&me, &staged).with_context(|| format!("copying to {}", staged.display()))?;
        if target.exists() {
            replace(&target, &dir.join(format!("{EXE}.old")))?;
        }
        replace(&staged, &target)?;
    }
    // Propagates the directory's ACL onto the files just placed.
    secure_dir(&dir, PROGRAM_SDDL)?;

    let service = match existing {
        Some(s) => {
            s.reconfigure(&target)?;
            s
        }
        None => scm.create(&target)?,
    };
    service.harden()?;

    let sid = service_sid()?;
    secure_dir(&data_dir(), &format!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a9;;;{sid})"))?;
    secure_dir(&config_dir(), &format!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FR;;;{sid})"))?;
    secure_dir(&log_dir(), &format!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;{sid})"))?;
    write_config(&config)?;

    service.start()?;
    if let Err(e) = service.wait_running(Duration::from_secs(30)) {
        if replaced && dir.join(format!("{EXE}.old")).exists() {
            eprintln!("the new version did not start ({e:#}); restoring the previous one");
            service.stop_and_wait()?;
            replace(&dir.join(format!("{EXE}.old")), &target)?;
            service.start()?;
        }
        return Err(e);
    }
    println!(
        "monitor-agent {AGENT_VERSION} {} and running as a Windows Service (LocalService).\n\
         hub: {}\nconfig: {}\nlog: {}",
        if upgrading { "updated" } else { "installed" },
        config.server,
        config_path().display(),
        log_path().display()
    );
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Moves `from` over `to`, replacing it. Renaming a running executable is
/// allowed on Windows; deleting it is not.
fn replace(from: &Path, to: &Path) -> Result<()> {
    let (f, t) = (wide_path(from), wide_path(to));
    // SAFETY: NUL-terminated paths.
    if unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), MOVEFILE_REPLACE_EXISTING) } == 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("moving {} to {}", from.display(), to.display()));
    }
    Ok(())
}

/// Written to a new file, then renamed over the old one, so a link planted
/// where the file goes is replaced rather than written through.
fn write_config(config: &Config) -> Result<()> {
    let path = config_path();
    let staged = path.with_extension(format!("tmp{}", std::process::id()));
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .with_context(|| format!("creating {}", staged.display()))?;
        f.write_all(config.render().as_bytes())?;
        f.sync_all()?;
    }
    replace(&staged, &path)?;
    Ok(())
}

// ---- uninstall, start, stop, status ----

pub fn uninstall() -> Result<()> {
    require_admin()?;
    let scm = Scm::open(SC_MANAGER_ALL_ACCESS)?;
    match scm.service(SERVICE_ALL_ACCESS) {
        Ok(s) => {
            s.stop_and_wait()?;
            s.delete()?;
            println!("service removed");
        }
        Err(e) if is(&e, ERROR_SERVICE_DOES_NOT_EXIST) => println!("no service to remove"),
        Err(e) => return Err(e),
    }
    let data = data_dir();
    if data.exists() {
        std::fs::remove_dir_all(&data).with_context(|| format!("removing {}", data.display()))?;
        println!("removed {} (configuration and logs)", data.display());
    }
    let dir = program_dir();
    if dir.exists() {
        let me = std::env::current_exe().ok();
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let p = entry.path();
            if me.as_deref().is_some_and(|m| same_file(m, &p)) {
                continue;
            }
            std::fs::remove_file(&p).with_context(|| format!("removing {}", p.display()))?;
        }
        if std::fs::remove_dir(&dir).is_err() {
            // This executable is the one installed there: Windows lets it go
            // only after exit. The installer script removes it then; otherwise
            // it goes at the next restart.
            for p in me.iter().chain(std::iter::once(&dir)) {
                let w = wide_path(p);
                unsafe { MoveFileExW(w.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
            }
            println!("{} will be removed once this program exits, or at the next restart", dir.display());
        } else {
            println!("removed {}", dir.display());
        }
    }
    Ok(())
}

pub fn start() -> Result<()> {
    let s = Scm::open(SC_MANAGER_CONNECT)?.service(SERVICE_START | SERVICE_QUERY_STATUS)?;
    s.start()?;
    s.wait_running(Duration::from_secs(30))?;
    println!("running");
    Ok(())
}

pub fn stop() -> Result<()> {
    let s = Scm::open(SC_MANAGER_CONNECT)?.service(SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    s.stop_and_wait()?;
    println!("stopped");
    Ok(())
}

pub fn status() -> Result<()> {
    let scm = Scm::open(SC_MANAGER_CONNECT)?;
    let s = match scm.service(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG) {
        Ok(s) => s,
        Err(e) if is(&e, ERROR_SERVICE_DOES_NOT_EXIST) => {
            println!("not installed");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let st = s.query()?;
    let (path, account, start) = s.config()?;
    let state = match st.dwCurrentState {
        SERVICE_RUNNING => "running",
        SERVICE_STOPPED => "stopped",
        2 => "starting",
        3 => "stopping",
        _ => "changing state",
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "service: {state} (pid {}), start: {}",
        st.dwProcessId,
        if start == SERVICE_AUTO_START { "automatic" } else { "not automatic" }
    );
    let _ = writeln!(out, "account: {account}\nexecutable: {path}");
    match Config::load() {
        Ok(c) => {
            let _ = writeln!(
                out,
                "hub: {}\ntoken: {}\ninterval: {} s\niface: {}\nexposure collection: {}",
                c.server,
                c.masked_token(),
                c.interval,
                if c.iface.is_empty() { "(default rules)" } else { &c.iface },
                if c.exposure { "on" } else { "off" }
            );
        }
        Err(e) => {
            let _ = writeln!(out, "config: {e:#}");
        }
    }
    print!("{out}");
    if let Ok(log) = std::fs::read_to_string(log_path()) {
        println!("last log lines ({}):", log_path().display());
        let lines: Vec<&str> = log.lines().collect();
        for l in &lines[lines.len().saturating_sub(15)..] {
            println!("  {l}");
        }
    }
    Ok(())
}

// ---- the Service Control Manager ----

struct Scm(SC_HANDLE);
struct Service(SC_HANDLE);

impl Drop for Scm {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn last_error(what: &str) -> anyhow::Error {
    anyhow::Error::new(std::io::Error::last_os_error()).context(what.to_owned())
}

fn is(e: &anyhow::Error, code: u32) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>().and_then(std::io::Error::raw_os_error) == Some(code as i32)
    })
}

impl Scm {
    fn open(access: u32) -> Result<Self> {
        let h = unsafe { OpenSCManagerW(null(), null(), access) };
        if h.is_null() {
            return Err(last_error("opening the Service Control Manager (run from an elevated PowerShell)"));
        }
        Ok(Self(h))
    }

    fn service(&self, access: u32) -> Result<Service> {
        let name = wide(SERVICE_NAME);
        let h = unsafe { OpenServiceW(self.0, name.as_ptr(), access) };
        if h.is_null() {
            return Err(last_error("opening the monitor-agent service"));
        }
        Ok(Service(h))
    }

    fn create(&self, exe: &Path) -> Result<Service> {
        let (name, display, account) = (wide(SERVICE_NAME), wide(DISPLAY_NAME), wide(ACCOUNT));
        let command = wide(&image_path(exe));
        let h = unsafe {
            CreateServiceW(
                self.0,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                command.as_ptr(),
                null(),
                null_mut(),
                null(),
                account.as_ptr(),
                null(),
            )
        };
        if h.is_null() {
            let e = last_error("creating the service");
            if is(&e, ERROR_SERVICE_EXISTS) {
                return self.service(SERVICE_ALL_ACCESS);
            }
            return Err(e);
        }
        Ok(Service(h))
    }
}

/// Quoted, so `C:\Program Files\...` cannot be read as `C:\Program.exe`.
fn image_path(exe: &Path) -> String {
    format!("\"{}\" service", exe.display())
}

impl Service {
    /// Puts back the expected configuration over whatever an existing service
    /// has, so a repair run also undoes changes made to it since.
    fn reconfigure(&self, exe: &Path) -> Result<()> {
        let (display, account, empty) = (wide(DISPLAY_NAME), wide(ACCOUNT), wide(""));
        let command = wide(&image_path(exe));
        let ok = unsafe {
            ChangeServiceConfigW(
                self.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                command.as_ptr(),
                null(),
                null_mut(),
                empty.as_ptr(),
                account.as_ptr(),
                empty.as_ptr(),
                display.as_ptr(),
            )
        };
        if ok == 0 {
            return Err(last_error("updating the service configuration"));
        }
        Ok(())
    }

    fn harden(&self) -> Result<()> {
        let mut description = wide("Reports this machine's metrics to a Monitor hub.");
        let d = SERVICE_DESCRIPTIONW { lpDescription: description.as_mut_ptr() };
        self.config2(SERVICE_CONFIG_DESCRIPTION, &d, "description")?;
        let mut actions = [
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5_000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 30_000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 60_000 },
        ];
        let f = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86_400,
            lpRebootMsg: null_mut(),
            lpCommand: null_mut(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        self.config2(SERVICE_CONFIG_FAILURE_ACTIONS, &f, "recovery actions")?;
        let flag = SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: 1 };
        self.config2(SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, &flag, "recovery on error exits")?;
        let sid = SERVICE_SID_INFO { dwServiceSidType: SERVICE_SID_TYPE_UNRESTRICTED };
        self.config2(SERVICE_CONFIG_SERVICE_SID_INFO, &sid, "service SID")?;
        // A double-NUL-terminated list: only the privilege every process needs.
        let mut privileges: Vec<u16> = "SeChangeNotifyPrivilege".encode_utf16().chain([0, 0]).collect();
        let p = SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: privileges.as_mut_ptr() };
        self.config2(SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, &p, "privileges")?;
        Ok(())
    }

    fn config2<T>(&self, level: u32, info: &T, what: &str) -> Result<()> {
        if unsafe { ChangeServiceConfig2W(self.0, level, (info as *const T).cast::<c_void>()) } == 0 {
            return Err(last_error(&format!("setting the service {what}")));
        }
        Ok(())
    }

    fn start(&self) -> Result<()> {
        if unsafe { StartServiceW(self.0, 0, null()) } == 0 {
            let e = last_error("starting the service");
            // ERROR_SERVICE_ALREADY_RUNNING
            if !is(&e, 1056) {
                return Err(e);
            }
        }
        Ok(())
    }

    fn query(&self) -> Result<SERVICE_STATUS_PROCESS> {
        let mut st: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
        let mut needed = 0u32;
        let ok = unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&mut st as *mut SERVICE_STATUS_PROCESS).cast(),
                std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            return Err(last_error("querying the service"));
        }
        Ok(st)
    }

    fn config(&self) -> Result<(String, String, u32)> {
        let mut buf = vec![0u64; 1024];
        let mut needed = 0u32;
        let cfg = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        if unsafe { QueryServiceConfigW(self.0, cfg, (buf.len() * 8) as u32, &mut needed) } == 0 {
            return Err(last_error("reading the service configuration"));
        }
        let c = unsafe { &*cfg };
        Ok(unsafe { (from_wide_ptr(c.lpBinaryPathName), from_wide_ptr(c.lpServiceStartName), c.dwStartType) })
    }

    fn wait_running(&self, limit: Duration) -> Result<()> {
        let start = Instant::now();
        loop {
            let st = self.query()?;
            match st.dwCurrentState {
                SERVICE_RUNNING => return Ok(()),
                SERVICE_STOPPED if start.elapsed() > Duration::from_secs(2) => {
                    bail!(
                        "the service stopped (exit code {}); see {}",
                        st.dwWin32ExitCode,
                        log_path().display()
                    )
                }
                _ if start.elapsed() > limit => {
                    bail!("the service did not start within {} s", limit.as_secs())
                }
                _ => std::thread::sleep(Duration::from_millis(250)),
            }
        }
    }

    fn stop_and_wait(&self) -> Result<()> {
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut st) } == 0 {
            let e = last_error("stopping the service");
            if !is(&e, ERROR_SERVICE_NOT_ACTIVE) {
                return Err(e);
            }
        }
        let start = Instant::now();
        while self.query()?.dwCurrentState != SERVICE_STOPPED {
            if start.elapsed() > Duration::from_secs(30) {
                bail!("the service did not stop within 30 s");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    fn delete(&self) -> Result<()> {
        if unsafe { DeleteService(self.0) } == 0 {
            return Err(last_error("deleting the service"));
        }
        Ok(())
    }
}

// ---- security ----

/// SYSTEM and Administrators full control, everyone else (Users) read and
/// execute. The DACL is protected, so nothing is inherited from above.
const PROGRAM_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";

fn require_admin() -> Result<()> {
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut size = sid.len() as u32;
    let mut member = 0;
    // SAFETY: a buffer of the maximum SID size; a null token checks this thread's.
    let ok = unsafe {
        CreateWellKnownSid(WinBuiltinAdministratorsSid, null_mut(), sid.as_mut_ptr().cast(), &mut size) != 0
            && CheckTokenMembership(null_mut(), sid.as_mut_ptr().cast(), &mut member) != 0
    };
    if !ok || member == 0 {
        bail!("this needs an elevated PowerShell: right-click PowerShell, Run as administrator");
    }
    Ok(())
}

/// `NT SERVICE\monitor-agent` as a SID string. It exists once the service does.
fn service_sid() -> Result<String> {
    let account = wide(&format!(r"NT SERVICE\{SERVICE_NAME}"));
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_len = sid.len() as u32;
    let mut domain = [0u16; 256];
    let mut domain_len = domain.len() as u32;
    let mut kind = 0;
    let ok = unsafe {
        LookupAccountNameW(
            null(),
            account.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut sid_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    if ok == 0 {
        return Err(last_error("looking up the service SID"));
    }
    let mut text: *mut u16 = null_mut();
    if unsafe { ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut text) } == 0 {
        return Err(last_error("formatting the service SID"));
    }
    let s = unsafe { from_wide_ptr(text) };
    unsafe { LocalFree(text as HLOCAL) };
    Ok(s)
}

/// Creates `dir` if needed and sets its owner and protected DACL from `sddl`,
/// which SetNamedSecurityInfoW also applies to what the directory already
/// holds. A directory that exists as a link (junction or symlink) is refused:
/// someone may have created it before the install to redirect what it writes.
fn secure_dir(dir: &Path, sddl: &str) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 || !meta.is_dir() {
            bail!("{} exists but is not a plain directory; remove it and run install again", dir.display());
        }
    }
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    apply_sddl(dir, sddl)
}

fn apply_sddl(path: &Path, sddl: &str) -> Result<()> {
    let text = wide(sddl);
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    } == 0
    {
        return Err(last_error("building a security descriptor"));
    }
    let result = (|| {
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl: *mut ACL = null_mut();
        let mut owner: PSID = null_mut();
        unsafe {
            if GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) == 0
                || GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
            {
                return Err(last_error("reading the security descriptor"));
            }
        }
        let p = wide_path(path);
        let rc = unsafe {
            SetNamedSecurityInfoW(
                p.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
                null_mut(),
                dacl,
                null(),
            )
        };
        if rc != 0 {
            return Err(anyhow::Error::new(std::io::Error::from_raw_os_error(rc as i32))
                .context(format!("setting permissions on {}", path.display())));
        }
        Ok(())
    })();
    unsafe { LocalFree(sd as HLOCAL) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_and_ignores_unknown_keys() {
        let c = Config {
            server: "https://hub.example.com".into(),
            token: "ab".repeat(32),
            interval: 2,
            iface: "以太网,-vEthernet (WSL)".into(),
            insecure: false,
            exposure: true,
        };
        assert_eq!(Config::parse(&c.render()).unwrap(), c);
        assert_eq!(Config::parse(&format!("{}FUTURE_KEY=1\n", c.render())).unwrap(), c);
        assert!(Config::parse("no equals sign").is_err());
    }

    #[test]
    fn options_merge_over_the_saved_config() {
        let saved = Config {
            server: "https://a.example".into(),
            token: "t".repeat(64),
            interval: 3,
            ..Config::default()
        };
        // An upgrade with no options keeps everything.
        let kept = merged_config(&[], Some(Config { ..saved_clone(&saved) })).unwrap();
        assert_eq!(kept, saved);
        let args: Vec<String> =
            ["--server", "https://b.example/", "--iface", "Ethernet 2"].map(String::from).into();
        let changed = merged_config(&args, Some(saved_clone(&saved))).unwrap();
        assert_eq!(
            (changed.server.as_str(), changed.iface.as_str(), changed.interval),
            ("https://b.example", "Ethernet 2", 3)
        );
        assert!(merged_config(&["--server".into(), String::new()], Some(saved_clone(&saved))).is_err());
        assert!(merged_config(&["--bogus".into()], None).is_err());
        // Exposure collection is switched only by name, and kept otherwise.
        let on = merged_config(&["--exposure".into(), "on".into()], Some(saved_clone(&saved))).unwrap();
        assert!(on.exposure);
        assert!(merged_config(&[], Some(saved_clone(&on))).unwrap().exposure, "an upgrade keeps it");
        assert!(!merged_config(&["--exposure".into(), "off".into()], Some(on)).unwrap().exposure);
        assert!(merged_config(&["--exposure".into(), "yes".into()], Some(saved_clone(&saved))).is_err());
        assert!(merged_config(&["--server".into(), "https://a.example".into()], None).is_err(), "no token");
        assert!(
            merged_config(
                &["--server".into(), "http://203.0.113.1:8080".into(), "--token".into(), "x".repeat(64)],
                None
            )
            .is_err(),
            "plain http to a remote hub needs --insecure"
        );
    }

    fn saved_clone(c: &Config) -> Config {
        Config::parse(&c.render()).unwrap()
    }

    #[test]
    fn the_token_is_never_shown_whole() {
        let c = Config { token: "0123456789abcdef".repeat(4), ..Config::default() };
        assert_eq!(c.masked_token(), "012345… (64 characters)");
        assert!(!c.render().is_empty());
    }

    #[test]
    fn the_service_command_line_is_quoted_and_carries_no_secret() {
        let p = image_path(Path::new(r"C:\Program Files\Monitor Agent\monitor-agent.exe"));
        assert_eq!(p, r#""C:\Program Files\Monitor Agent\monitor-agent.exe" service"#);
    }
}
