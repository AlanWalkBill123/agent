**Custom Linux agent edition** (Linux 增强版) 1.3.1.1, built on the official agent **monitor-probe/agent v1.3.1**.

## What changed

- **Upstream v1.3.1:** dependency updates, among them `serde_json` 1.0.157, which fixes RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659 (1.3.0.2 ships 1.0.154), and `if-addrs` 0.16. Built with the Rust toolchain upstream pins (1.100.1).
- **The official installer of upstream hub v1.6.1** is embedded in the signed `install-custom.sh` (SHA-256 `ac895c9eaa4d4d93bda42b115fe47a3e1a8a4ab77a89d725074da9d7f5fc8d9d`). Where systemd lacks CAP_SYS_ADMIN, as in unprivileged containers and rootless Podman, it leaves out `RestrictSUIDSGID=`, `PrivateDevices=` and `RestrictAddressFamilies=`, whose seccomp filters made the unit fail there (217/USER).
- **The installer's sandbox rule follows it.** Before changing an installed agent, the unit must carry `User=monitor-agent`, `NoNewPrivileges=yes`, `ProtectSystem=strict` and `ProtectHome=yes`, and `PrivateDevices=yes` wherever systemd holds CAP_SYS_ADMIN, by the official installer's own test. On those machines nothing is relaxed. Without it, 1.3.0.2 would refuse to switch or update a node whose unit the new official installer had written.
- **The closing status shows the machine after the change** (agent, version, exposure), not before it.
- No new privilege, capability, group or sudo rule. Exposure collection, its defaults and its limits are those of 1.3.0.2.
- Binaries: `monitor-agent-custom-x86_64-unknown-linux-musl` and `monitor-agent-custom-aarch64-unknown-linux-musl`, reporting version `1.3.1.1`, edition `custom-linux`.

## Trust

- To be signed offline with the **current** key: id `c826f2eb00a37af9`. The binaries also trust the **next** key `c3c7c89d2a705685`. The keys are unchanged.
- **The bootstrap is unchanged** (SHA-256 begins `55e5e4abd9411b1c`): a bootstrap you saved for 1.3.0.2 installs this release with `version=1.3.1.1`.
- **The hub's one command** (hub `v1.6.1-custom.1` and later, which pins this release) needs no OpenSSL and trusts the hub for a first install, as `install.sh` does; on a node already running Linux 增强版, the installed agent verifies the release first. See `custom/LINUX.md`, "Two ways to install".
- **Updates** are verified by the installed agent's compiled-in keys: from 1.3.0.2, the update page's command (`--upgrade --from hub|github --version 1.3.1.1`).

## Rollback

- `install-custom.sh --rollback` restores the previous custom release (1.3.0.2), verified again.
- The 「Linux」 tab's command returns the node to the official agent with collection off.

## Requirements

- curl and standard tools for the hub's one command; curl and OpenSSL 3 or later for the independent bootstrap.
- systemd or OpenRC.
