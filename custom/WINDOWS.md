# Monitor Agent for Windows (enhanced fork)

A native Windows x86-64 build of the official agent (currently v1.3.1). It uses the same
protocol, TLS, authentication, reconnection, reporting and TCP probing code
(`src/main.rs`, unchanged apart from choosing the collector and an entry
point). Windows-specific code lives in `src/windows/`.

| | |
|---|---|
| Reported version | `1.3.1.1`: upstream base 1.3.1, Windows build 1 (`WINDOWS_REVISION`) |
| Cargo version | `1.3.1`, upstream's, unchanged |
| Release tag | `custom-v1.3.1.1` |
| Release asset | `monitor-agent-x86_64-pc-windows-msvc.exe` (static CRT; no VC++ redistributable needed) |
| Supported systems | Windows 10 / Windows Server 2016 and later, 64-bit |

This is not an official upstream agent. Linux nodes keep using the official,
signed agent, and nothing here changes it.

## Install, upgrade, uninstall

From the hub panel: Nodes → install (download icon) → **Windows**. Copy the
one-line command and paste it into an **elevated** PowerShell (5.1 or 7). The
hub serves `install.ps1` and the executable itself. The script checks the
executable's SHA-256 against the value the hub pinned, installs the service,
and reports success only once the agent has connected.

- **Upgrade:** Panel → 更新 → Windows agent → copy the command. It carries
  no token and keeps the machine's configuration.
- **Uninstall:** shown when deleting the node, or run
  `install.ps1 -Uninstall`. Removes the service, the program, the
  configuration and the logs.

On the machine itself (elevated):

```
monitor-agent.exe status | start | stop | uninstall | version
monitor-agent.exe install --iface "Ethernet 2"   # change an option, keep the rest
monitor-agent.exe diag                           # one sample, and every adapter with the rule's verdict
```

## Security model

| Item | Setting |
|---|---|
| Executable | `C:\Program Files\Monitor Agent\monitor-agent.exe`. The directory has a protected DACL: SYSTEM and Administrators full control, Users read and execute. It is owned by Administrators. |
| Configuration | `C:\ProgramData\monitor-agent\config\agent.env` (hub URL and token). Readable only by SYSTEM, Administrators and `NT SERVICE\monitor-agent`. The service cannot change it, and ordinary users have no access. |
| Logs | `C:\ProgramData\monitor-agent\logs\agent.log`, plus `.1` after 1 MiB. UTC timestamps. Writable only by the service SID; no access for ordinary users. |
| Account | `NT AUTHORITY\LocalService`, never LocalSystem. It has a service SID (unrestricted), and its privileges are limited to `SeChangeNotifyPrivilege`. |
| Service command line | `"C:\Program Files\Monitor Agent\monitor-agent.exe" service`. Quoted (no unquoted-path hijack), and it carries no token. |
| Start and recovery | Automatic start. Restarts 5, 30 and 60 s after a failure, also after an error exit; the counter resets daily. |
| DLL loading | The executable is linked with `/DEPENDENTLOADFLAG:0x800`, so imported DLLs are loaded from System32 only. Its own directory is admin-only anyway. |
| Installation | Requires elevation. The download lands in the admin-only program directory and is hash-checked and PE-checked there before it runs. The token reaches the agent through an environment variable, so it is not on a process command line. Existing directories that are links (junctions) are refused. The ACLs and owner are reset on every install. The configuration is written to a new file and renamed into place, so a planted link is replaced rather than written through. |
| Upgrade | The new executable is copied beside the old one and swapped by rename. The previous one is kept as `.old`, and restored automatically if the new one fails to start. |

The PowerShell installer runs as a script block. It changes no execution
policy, enables TLS 1.2 for its own process only, and writes nothing except
the agent's files.

Like the Linux command, the install command contains the node token, so it
lands in PowerShell's history (PSReadLine) and in script-block logging if that
is enabled. Rotate the token in the panel if the history is exposed.

All collection works under LocalService. CI checks this: the service test
fails on any collection error in the service's log.

## What is reported, and how it differs from Linux

| Field | Windows source | Notes |
|---|---|---|
| `cpu` | `GetSystemTimes` busy share | The same as Linux. |
| `load` | Windows has no load average | An approximation: a 1, 5 and 15 minute average of running threads (CPU busy share × logical processors) plus waiting ones (`\System\Processor Queue Length`). Unlike Linux it leaves out threads blocked on I/O, and it starts at the current value rather than from boot. |
| `mem_*` | `GlobalMemoryStatusEx` | Used = total − available. Standby cache counts as available, as with `MemAvailable`. |
| `swap_*` | The page files' size and pages in use (`SystemPageFileInformation`) | Not the commit charge. 0 / 0 when there is no page file. |
| `disk_*` | Fixed volumes that are mounted, each counted once | Removable, optical, network and RAM drives are left out, as are unmounted system partitions. Unreadable volumes are logged at startup. |
| `net_*` | `GetIfTable2` byte counters; see below | |
| `tcp` | All TCP sockets of both families (TCP tables) | Includes listening and TIME_WAIT sockets, as Linux's `inuse + tw` does. |
| `udp` | UDP endpoints of both families | |
| `procs` | `GetPerformanceInfo` process count | |
| `uptime` | `GetTickCount64` | |
| `boot_id` | The kernel's boot GUID (`SystemBootEnvironmentInformation`), plus a digest of the counted adapters | |
| `os` / `kernel` | Product name and release (`Windows Server 2022 Datacenter 21H2`; Windows 11 is recognised by its build) / `10.0.<build>.<UBR>` | |
| `virt` | The CPUID hypervisor signature | Same vocabulary as Linux (kvm, hyper-v, xen, …). Clouds often give Windows guests Hyper-V's interface (`Microsoft Hv`). KVM's or Xen's own signature at leaf 0x40000100 then names the real hypervisor. Failing that come the firmware strings: VMware, Hyper-V's own "Virtual Machine", Xen, AWS, Google. These also cover a VM whose Windows runs VBS, which makes CPUID show Windows' own nested hypervisor. With no evidence at all, the root partition (a Hyper-V host or a VBS machine) reads `none`, and an unnamed guest reads `vm`. `diag` prints this evidence. Containers are not detected. |
| `ipv4` / `ipv6` | `GetAdaptersAddresses` | Public addresses first, then stable IPv6 before temporary or deprecated ones. VPN, WSL and container adapters lend no address. WARP's shared range is never reported. |

### Traffic accounting

Windows lists one network card several times. CI measured this on a GitHub
Windows runner, an Azure Hyper-V VM with accelerated networking, against an
81.6 MB download:

| Rule | Counted ÷ actual |
|---|---|
| Every adapter (what a naive port counts) | 5.04× |
| Every hardware adapter | 2.02× |
| **This agent** | **1.008×** |

The 5× comes from lightweight-filter rows (WFP, QoS…): each repeats its
adapter's bytes. The 2× comes from the SR-IOV virtual function (Mellanox),
which repeats the synthetic Hyper-V adapter's bytes. The default rule counts
an adapter only if it is all of the following:
- a hardware adapter
- not a filter
- not the virtual function of a bonded pair (same MAC; the Hyper-V synthetic
  adapter is kept)
- not a loopback, tunnel or proprietary-virtual type
- not named like a VPN or virtual network (WSL, Hyper-V switch, Docker,
  WireGuard, Tailscale, ZeroTier, OpenVPN/TAP…)

`--iface` overrides the rule, as on Linux. It takes full adapter names, and
on Windows these may contain spaces and any script: `Ethernet 2`, `以太网`,
`-vEthernet (WSL)`. `monitor-agent.exe diag` shows every adapter with the
verdict, which is the first thing to run on a new machine.

Counters are cumulative since boot, and the hub accumulates them exactly as
for Linux. A change in the set of counted adapters changes `boot_id`, so the
hub re-baselines instead of booking an adapter's lifetime bytes.

## Exposure collection (Phase 11, from 1.3.0.2)

Off by default. An Administrator on the machine switches it on and off; the
hub cannot:

```powershell
& "$env:ProgramFiles\Monitor Agent\monitor-agent.exe" install --exposure on    # or off
& "$env:ProgramFiles\Monitor Agent\monitor-agent.exe" status                   # shows "exposure collection: on"
& "$env:ProgramFiles\Monitor Agent\monitor-agent.exe" exposure-check           # one collection, printed, not sent
```

The setting is `MONITOR_EXPOSURE=1` in the protected `agent.env`; upgrades
keep it. Every 15 minutes the service reads `GetExtendedTcpTable` (listeners)
and `GetExtendedUdpTable` for both families. The table class Windows offers
carries owning PIDs; they are read past and never kept, and no process is
opened. Reported: protocol, local address, port, socket count, whether a UDP
port is in Windows' dynamic range (49152–65535). The scope is the machine
(`host`): Windows has no network namespaces to confine a service. Nothing
needs a privilege the service lacks; CI checks the real service
(LocalService, `SeChangeNotifyPrivilege` only) end to end against a hub
(hub repository, `scripts/custom-windows-e2e.ps1`). Semantics on the hub:
`custom/EXPOSURE.md` there; the Linux edition: `custom/LINUX.md` here.

## Tested, and what still needs a real machine

CI runs on `windows-latest`, a Windows Server 2025 Hyper-V guest:
- **Collection:** clippy, and unit tests that read every metric from the real
  system.
- **Traffic:** accuracy against a download of known size.
- **Service:** install, account, ACLs and privileges, logging under
  LocalService, stop and start, crash recovery, upgrade with the
  configuration kept, reconfiguration, uninstall and reinstall.
- **Hub end to end:** the hub repository runs the real hub under WSL1 and
  tests installing with the panel's command in Windows PowerShell 5.1, data
  and traffic reaching the hub, reconnection, upgrade, refusal of a tampered
  hash, and uninstall.

Not covered by CI, and part of acceptance on a real VPS:
- other hypervisors (KVM/virtio, VMware, Xen) and their adapters
- physical machines
- Windows Server 2016/2019 and client Windows
- VPN clients actually installed
- reboot behaviour
- long-running stability

## Real-world acceptance (owner's VMware VPS, December 2026)

On a VMware Windows VPS (AMD EPYC 7K62, 4 vCPU) connected to the production
hub (v1.6.0-custom.1) through a disposable node:
- The service ran under LocalService, the node was online, and hardware
  information was reported. The 4 vCPUs were counted correctly.
- **Traffic, as the owner measured it on the adapters:**
  - The test was a 104,857,600-byte (100 MiB) download, taking 15.1 s.
  - Both active adapters are counted: `Ethernet0 2` (Intel 82574L) and
    `Ethernet1` (VMXNET3).
  - During the download they moved 113.44 MB in total. Allowing about
    4.37 MB of background traffic (5.80 MB measured over 20 s beforehand),
    that is about 109.07 MB, roughly 4% above the payload. That is
    consistent with protocol overhead and background variation.
  - `Ethernet1` stayed at its background level, so there is no sign of the
    two adapters counting the same packets. Both remain counted, and no
    further deduplication was added.
  - Not verified on that VPS: the traffic the hub finally booked. CI checks
    hub booking against a known download on a GitHub runner.
- **`virt` read `none` there** with candidates up to `e6f376e`. It was fixed
  in `e74f3c8`, which was released as `custom-v1.3.0.1`, and confirmed on the
  VPS:
  ```
  virt=vmware hypervisor_bit=1 leaf_40000000="Microsoft Hv" max_leaf=0x4000000c leaf_40000100="\0\0\0\0\0\0\0\0\0\0\0\0" root_partition=1 firmware="VMware, Inc." / "VMware20,1"
  ```
  This is a VMware VM whose Windows runs its own hypervisor, so only the
  firmware names VMware.
- **Also confirmed on the VPS with `custom-v1.3.0.1`:**
  - SHA-256 check and in-place upgrade, with configuration and token kept
  - LocalService, automatic start, connection to the hub
  - one-click installation through hub `v1.6.0-custom.2` (production
    acceptance)
- **Not verified on a real VPS:** persistence across a reboot, and the
  hub's booked traffic total.

## Acceptance test on a VPS (disposable node)

1. In the hub, add a node named, for example, `win-test`. Do not reuse a
   production node.
2. Install, using its install dialog → Windows → copy, in an elevated
   PowerShell on the VPS. Expect `connected. monitor-agent 1.3.0.1 is
   installed…`.
3. Check:
   - `monitor-agent.exe diag`: only the real NIC has `counted=1`.
   - `monitor-agent.exe status`: running, LocalService.
   - In the panel, the node is online with OS, CPU, memory, disk and
     traffic.
4. Download a file of known size and compare the node's traffic increase.
5. Reboot the VPS. The node comes back online without action.
6. Run the upgrade command from the 更新 page. The configuration is kept.
7. Run the uninstall command from the node's delete dialog, or
   `install.ps1 -Uninstall`. Nothing is left in `C:\Program Files\Monitor Agent`
   or `C:\ProgramData\monitor-agent`.
8. Delete the test node in the panel.
