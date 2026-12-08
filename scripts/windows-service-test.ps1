# Enhanced fork: Windows Service lifecycle and security test.
# Run elevated on a disposable Windows machine (CI runner). It installs, checks,
# breaks, upgrades, reconfigures and uninstalls the service against an
# unreachable hub, with a throwaway token.
#   pwsh scripts/windows-service-test.ps1 -Exe target\release\monitor-agent.exe
param([Parameter(Mandatory)] [string] $Exe)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Name = 'monitor-agent'
$ProgramDir = Join-Path $env:ProgramFiles 'Monitor Agent'
$Installed = Join-Path $ProgramDir 'monitor-agent.exe'
$DataDir = Join-Path $env:ProgramData 'monitor-agent'
$Config = Join-Path $DataDir 'config\agent.env'
$Log = Join-Path $DataDir 'logs\agent.log'
$Token = -join ((1..32) | ForEach-Object { '{0:x2}' -f (Get-Random -Maximum 256) })

function Pass($what) { Write-Host "PASS: $what" }
function Fail($what) { throw "FAIL: $what" }
function Run([string[]] $a) {
    $out = & $script:Current @a 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { Fail "monitor-agent $($a -join ' ') exited $LASTEXITCODE`n$out" }
    $out
}
function WaitFor([scriptblock] $cond, [string] $what, [int] $seconds = 30) {
    for ($i = 0; $i -lt $seconds * 4; $i++) { if (& $cond) { return } ; Start-Sleep -Milliseconds 250 }
    Fail "timed out waiting for $what"
}
function Svc { Get-CimInstance Win32_Service -Filter "Name='$Name'" }
function LogText { if (Test-Path $Log) { Get-Content $Log -Raw } else { '' } }

$script:Current = (Resolve-Path $Exe).Path
$version = Run @('version')
if ($version -notmatch 'monitor-agent (\d+\.\d+\.\d+\.\d+) \(windows') { Fail "version: $version" }
Pass "version $($Matches[1])"

# ---- install ----
$env:MONITOR_TOKEN = $Token
$out = Run @('install', '--server', 'https://127.0.0.1:9', '--interval', '2')
Remove-Item Env:MONITOR_TOKEN
Write-Host $out
$s = Svc
if ($s.State -ne 'Running') { Fail "state $($s.State)" }
if ($s.StartName -ne 'NT AUTHORITY\LocalService') { Fail "account $($s.StartName)" }
if ($s.StartMode -ne 'Auto') { Fail "start mode $($s.StartMode)" }
if ($s.PathName -ne "`"$Installed`" service") { Fail "image path $($s.PathName)" }
if ($s.PathName -match $Token) { Fail 'token in the service command line' }
Pass 'service installed: running, LocalService, automatic start, quoted path without the token'

$owner = (Invoke-CimMethod -InputObject (Get-CimInstance Win32_Process -Filter "ProcessId=$($s.ProcessId)") -MethodName GetOwner)
if ("$($owner.Domain)\$($owner.User)" -ne 'NT AUTHORITY\LOCAL SERVICE') { Fail "process runs as $($owner.Domain)\$($owner.User)" }
Pass 'the service process runs as NT AUTHORITY\LOCAL SERVICE'

$qf = sc.exe qfailure $Name | Out-String
if ($qf -notmatch 'RESTART -- Delay = 5000' -or $qf -notmatch 'RESET_PERIOD \(in seconds\)\s*: 86400') { Fail "recovery: $qf" }
$sid = sc.exe qsidtype $Name | Out-String
if ($sid -notmatch 'SERVICE_SID_TYPE:\s*UNRESTRICTED') { Fail "sid type: $sid" }
$privs = sc.exe qprivs $Name | Out-String
if ($privs -notmatch 'SeChangeNotifyPrivilege' -or @($privs -split "`n" | Where-Object { $_ -match 'Se\w+Privilege' }).Count -ne 1) { Fail "privileges: $privs" }
Pass 'recovery 5/30/60 s, service SID, privileges limited to SeChangeNotifyPrivilege'

# ---- permissions ----
$admins = 'BUILTIN\Administrators', 'NT AUTHORITY\SYSTEM'
function Rights($path) { (Get-Acl $path).Access | ForEach-Object { [pscustomobject]@{ Who = "$($_.IdentityReference)"; Rights = "$($_.FileSystemRights)"; Type = "$($_.AccessControlType)" } } }
# Directories carry a protected DACL; the files in them inherit it, so for a
# file only the effective entries are checked.
function AssertOnly($path, [hashtable] $allowed) {
    $acl = Get-Acl $path
    if ((Test-Path $path -PathType Container) -and -not $acl.AreAccessRulesProtected) { Fail "$path inherits permissions" }
    foreach ($r in Rights $path) {
        if ($admins -contains $r.Who) { continue }
        if (-not $allowed.ContainsKey($r.Who)) { Fail "$path grants $($r.Who) $($r.Rights)" }
        if ($r.Rights -notmatch $allowed[$r.Who]) { Fail "$path grants $($r.Who) $($r.Rights), expected $($allowed[$r.Who])" }
    }
}
$exec = '^ReadAndExecute, Synchronize$'
AssertOnly $ProgramDir @{ 'BUILTIN\Users' = $exec }
AssertOnly $Installed @{ 'BUILTIN\Users' = $exec }
AssertOnly (Split-Path $Config) @{ 'NT SERVICE\monitor-agent' = '^Read, Synchronize$' }
AssertOnly $Config @{ 'NT SERVICE\monitor-agent' = '^Read, Synchronize$' }
AssertOnly (Split-Path $Log) @{ 'NT SERVICE\monitor-agent' = '^Modify, Synchronize$' }
if ((Get-Acl $ProgramDir).Owner -ne 'BUILTIN\Administrators') { Fail "owner $((Get-Acl $ProgramDir).Owner)" }
Pass 'ACLs: program files read/execute for Users; config readable only by the service SID and admins; logs writable only by the service SID'

# ---- logging and collection under LocalService ----
WaitFor { (LogText) -match 'counting traffic on: ' -and (LogText) -match 'session ended' } 'the service log'
$text = LogText
if ($text -notmatch '(?m)^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ monitor-agent \d+\.\d+\.\d+\.\d+ starting as a service') { Fail "log format:`n$text" }
if ($text -match $Token) { Fail 'token in the log' }
if ($text -match 'unavailable|cannot be read|failed;') { Fail "a metric could not be collected under LocalService:`n$text" }
Write-Host $text
Pass 'log: timestamped upstream lines, no token, no collection failure under LocalService'

$status = Run @('status')
if ($status -notmatch 'service: running' -or $status -match $Token -or $status -notmatch '\(64 characters\)') { Fail "status: $status" }
Pass 'status shows the state and a masked token'

# ---- stop, start, crash recovery ----
Run @('stop') | Out-Null
if ((Svc).State -ne 'Stopped') { Fail 'stop' }
WaitFor { (LogText) -match 'stop requested' } 'the stop line'
Pass 'graceful stop'
Run @('start') | Out-Null
$before = (Svc).ProcessId
Stop-Process -Id $before -Force
WaitFor { $s = Svc; $s.State -eq 'Running' -and $s.ProcessId -ne $before } 'recovery after a crash' 40
Pass 'killed, restarted by the recovery actions'

# ---- upgrade keeps the configuration; options change it ----
$hash = (Get-FileHash $Config).Hash
$staging = Join-Path $env:RUNNER_TEMP 'upgrade'
New-Item -ItemType Directory -Force $staging | Out-Null
Copy-Item $Exe (Join-Path $staging 'monitor-agent.exe')
$script:Current = Join-Path $staging 'monitor-agent.exe'
$out = Run @('install')
if ($out -notmatch 'updated') { Fail "upgrade: $out" }
if ((Get-FileHash $Config).Hash -ne $hash) { Fail 'the upgrade changed the configuration' }
if ((Svc).State -ne 'Running') { Fail 'not running after the upgrade' }
if (-not (Test-Path "$Installed.old")) { Fail 'no .old kept for rollback' }
Pass 'upgrade: executable replaced, configuration untouched, service running'
Run @('install', '--interval', '3') | Out-Null
$cfg = Get-Content $Config -Raw
if ($cfg -notmatch 'MONITOR_INTERVAL=3' -or $cfg -notmatch "MONITOR_TOKEN=$Token") { Fail "reconfigure: $cfg" }
AssertOnly $Config @{ 'NT SERVICE\monitor-agent' = '^Read, Synchronize$' }
Pass 'reconfigure: interval changed, token kept, permissions kept'

# ---- exposure collection: off unless an Administrator switches it on ----
if ($cfg -notmatch 'MONITOR_EXPOSURE=0') { Fail "exposure collection is not off by default: $cfg" }
Run @('install', '--exposure', 'on') | Out-Null
$cfg = Get-Content $Config -Raw
if ($cfg -notmatch 'MONITOR_EXPOSURE=1' -or $cfg -notmatch "MONITOR_TOKEN=$Token" -or $cfg -notmatch 'MONITOR_INTERVAL=3') { Fail "exposure on: $cfg" }
AssertOnly $Config @{ 'NT SERVICE\monitor-agent' = '^Read, Synchronize$' }
WaitFor { (LogText) -match 'exposure collection is enabled on this node' } 'the exposure notice in the service log'
if ((Svc).StartName -ne 'NT AUTHORITY\LocalService') { Fail 'the account changed' }
$privs = sc.exe qprivs $Name | Out-String
if (@($privs -split "`n" | Where-Object { $_ -match 'Se\w+Privilege' }).Count -ne 1) { Fail "privileges changed: $privs" }
Run @('install') | Out-Null
if ((Get-Content $Config -Raw) -notmatch 'MONITOR_EXPOSURE=1') { Fail 'an upgrade dropped the exposure setting' }
if ((Run @('status')) -notmatch 'exposure collection: on') { Fail 'status does not show exposure' }
Run @('install', '--exposure', 'off') | Out-Null
if ((Get-Content $Config -Raw) -notmatch 'MONITOR_EXPOSURE=0') { Fail 'exposure off' }
Pass 'exposure: off by default; on and off only through install by an Administrator; kept by upgrades; account and privileges unchanged'

# ---- uninstall, reinstall, uninstall ----
$script:Current = $Installed
Run @('uninstall') | Write-Host
if (Svc) { Fail 'service still present' }
if (Test-Path $DataDir) { Fail 'configuration and logs left behind' }
WaitFor { Remove-Item -Recurse -Force $ProgramDir -ErrorAction SilentlyContinue; -not (Test-Path $ProgramDir) } 'the program directory'
Pass 'uninstall from the installed copy: service, config, logs and program files removed'

$script:Current = Join-Path $staging 'monitor-agent.exe'
$env:MONITOR_TOKEN = $Token
Run @('install', '--server', 'https://127.0.0.1:9') | Out-Null
Remove-Item Env:MONITOR_TOKEN
if ((Svc).State -ne 'Running') { Fail 'reinstall' }
Run @('uninstall') | Out-Null
if ((Svc) -or (Test-Path $ProgramDir) -or (Test-Path $DataDir)) { Fail 'second uninstall left something behind' }
Pass 'reinstall after uninstall, then a complete uninstall from outside the program directory'

Write-Host 'all service checks passed'
