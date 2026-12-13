Published 2026-12-10 (build run 48474605676, publish run 48481205984, commit `cf4653a`).

**Custom Linux agent edition** (Linux 增强版) 1.3.0.2, built on the official agent **monitor-probe/agent v1.3.0**. The agent itself is unchanged from 1.3.0.1 apart from its version; this release changes how it is installed, switched and updated.

## What changes

- **One installation command per edition.** The panel's 「Linux 增强版」 tab (hub `v1.6.0-custom.9`) shows one line for your own **Linux 增强版引导脚本** (bootstrap): it installs Linux 增强版 on a new VPS, replaces the official agent on an existing one (same node, token and configuration), or updates or reinstalls Linux 增强版. A run with nothing to change changes nothing and does not restart the agent. The 「Linux」 tab's official command, unchanged, returns a node to the official agent.
- **Exposure collection.** On when Linux 增强版 is installed fresh or replaces the official agent; kept as it is on every update and reinstall; `install-custom.sh --exposure off|on` on the node. Notifications are configured on the hub and stay off by default.
- **Fresh installs without a hub-provided installer.** The official installer is embedded byte for byte in the signed `install-custom.sh` (SHA-256 `531df08d433bd4d25fa6dc6d481d3adb50e64ca651b1aa4c7f795295733cd07d`, the hub's `install.sh`) and runs with the verified custom binary.
- **Updates from the update page.** `install-custom.sh --upgrade --from hub|github --version V`: the installed agent verifies the release with its own keys before anything downloaded runs; downgrades and edition changes are refused.
- **Installer safety:** a lock, recovery of interrupted runs, rollback when the new agent does not start or reports the wrong version, an unconfirmed hub connection reported rather than rolled back (exit 3), and `--dry-run`.
- Binaries: `monitor-agent-custom-x86_64-unknown-linux-musl` and `monitor-agent-custom-aarch64-unknown-linux-musl`, reporting version `1.3.0.2`, edition `custom-linux`.

## Trust

- Signed offline with the **current** key: id `c826f2eb00a37af9`, fingerprint `c826f2eb00a37af989a771107b9675b4680e96d3deb7b73ae778b2d3fd724eda`. The binaries also trust the **next** key `c3c7c89d2a705685` (`c3c7c89d2a70568585d3a52cbcc72a070f30711a8a51ef4804abfd9cc4212a25`).
- **First install or switch:** with the bootstrap you keep yourself. Compare its two fingerprints with your own record once when you save it, and note its SHA-256 (printed by custom-ci for this commit). Never take the bootstrap from the hub. Without the bootstrap, the manual procedure in `custom/LINUX.md` still works.
- **Updates** are verified by the installed agent's compiled-in keys.

## Upgrading from 1.3.0.1

Nodes installed from 1.3.0.1 keep its installer, which has no `--upgrade`: update them once with the installation command (bootstrap and the panel's line). Collection stays as it is. From then on, the update page's command works.

## Rollback

- `install-custom.sh --rollback` restores the previous custom release, verified again.
- The 「Linux」 tab's command returns the node to the official agent with collection off.

## Requirements

- curl and OpenSSL 3 or later on the node for the bootstrap; without OpenSSL 3, verify on another machine and use `--manifest-sha256` (`custom/LINUX.md`).
- systemd or OpenRC.
