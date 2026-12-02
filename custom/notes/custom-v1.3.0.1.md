First release of the native Windows agent, built on the official agent **monitor-probe/agent v1.3.0**.

This release contains the Windows executable only. Linux nodes keep using the official, signed agent, which this fork does not change or republish.

## What it is

- **Same core as upstream.** It uses the official agent's protocol, TLS, authentication, reconnection, reporting and TCP probing code, unchanged. Windows support is a separate collector plus a service wrapper.
- **Reported version `1.3.0.1`.** That is the upstream base plus the Windows build number, so the hub's version comparison orders it correctly.
- **Distribution.** It is installed through the enhanced hub (`ghcr.io/alanwalkbill123/monitor`, from `v1.6.0-custom.2`), which bundles this exact executable, pinned by SHA-256, and serves a one-line PowerShell installer. No GitHub access is needed on the Windows machine.

## Security

- Runs as a Windows Service under **LocalService**, with a service SID and only `SeChangeNotifyPrivilege`.
- Program files sit in an admin-only directory; the token is readable only by the service.
- The service command line is quoted and contains no token.
- Imported DLLs load from System32 only.
- The installer checks the download's SHA-256 before running it, and changes no execution policy.
- Upgrades keep the configuration and roll back automatically if the new version fails to start.

## Traffic accounting

CI measured traffic on an Azure Hyper-V VM against a known download:

| Rule | Counted ÷ actual |
|---|---|
| This agent | 1.008× |
| Every hardware adapter | 2.02× |
| Every adapter (a naive port) | 5.04× |

The rule skips:
- lightweight filters
- an SR-IOV virtual function bonded under its synthetic adapter
- tunnels and VPNs
- virtual networks

`--iface` overrides it, and `monitor-agent.exe diag` shows every adapter's verdict.

## Known limitations

- **`load`** is an approximation (running plus waiting threads, averaged over 1, 5 and 15 minutes). Windows keeps no load average.
- **x86-64 only.** Windows 10 / Server 2016 or later.
- **Not covered by CI:** physical machines, KVM and Xen guests, and installed VPN clients. Run `diag` on a new machine.
- **Accepted on a VMware VPS:** the owner tested this agent on a real VMware Windows VPS (two adapters, see `custom/WINDOWS.md`). Adapter traffic was within about 4% of a 100 MiB payload. The hub's booked total was not separately checked there.
- **Token in shell history.** As with Linux, the install command contains the node token, so it lands in PowerShell's history.

See `custom/WINDOWS.md` for the metric definitions, the full security model and the acceptance procedure.
