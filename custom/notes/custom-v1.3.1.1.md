Windows agent **1.3.1.1**, built on the official agent **monitor-probe/agent v1.3.1**.

## What changed

- **Upstream v1.3.1:** dependency updates, among them `serde_json` 1.0.157, which fixes RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659 (1.3.0.2 ships 1.0.154). Built with the Rust toolchain upstream pins (1.100.1).
- Nothing else changes on Windows. The collector, the service account and its privileges (`SeChangeNotifyPrivilege` only), the file permissions, the installer and the optional exposure collection are those of 1.3.0.2.
- Upstream now denies unused dependencies. Two of upstream's dependencies are used only on Linux (`if-addrs`, `rustix`); the Windows code names them so the rule holds without changing upstream's dependency list. Neither is linked into the executable.

Upgrade with the hub's Windows upgrade command once the hub bundles this version (hub `v1.6.1-custom.1`). Configuration, the token and the exposure setting are kept. 1.3.0.2 keeps working with that hub.
