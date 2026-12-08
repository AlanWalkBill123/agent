First release of the **custom Linux agent edition** 1.3.0.1, built on the official agent **monitor-probe/agent v1.3.0**.

This is not the official agent. Nodes that do not need exposure monitoring keep the official agent and the hub's `install.sh`, which this release does not change.

## What it is

- The upstream agent plus **opt-in exposure collection** for the hub's 暴露面监控 (hub `v1.6.0-custom.8` or later). Every 15 minutes it reports listening TCP and bound UDP endpoints, IPv4 and IPv6, read from `/proc/net`. No process names, PIDs, users, command lines, remote addresses, environment or files are reported.
- **Off until root enables it on the node** (`MONITOR_EXPOSURE=1`, or `install-custom.sh --exposure on`). The hub cannot switch it on.
- **No new privilege.** The user, unit and sandbox are the official agent's: no capability, group, sudo rule or helper. The agent never updates itself.
- Binaries: `monitor-agent-custom-x86_64-unknown-linux-musl` and `monitor-agent-custom-aarch64-unknown-linux-musl`, reporting version `1.3.0.1`, edition `custom-linux`.

## Trust

- Each release is signed offline by the owner's Ed25519 key. The signature covers a manifest of the name, edition, version, architecture, commit, and the size and SHA-256 of both the binary and `install-custom.sh`.
- Signed with the **current** key: id `c826f2eb00a37af9`, fingerprint `c826f2eb00a37af989a771107b9675b4680e96d3deb7b73ae778b2d3fd724eda`.
- The binaries also trust the **next** key, kept for rotation: id `c3c7c89d2a705685`, fingerprint `c3c7c89d2a70568585d3a52cbcc72a070f30711a8a51ef4804abfd9cc4212a25`.
- **First switch from the official agent:** compare the key with the fingerprint from your own record, not with this page. Verify the signature and both files *before* running the installer, then run `install-custom.sh --first-install --trust-key release.pem --fingerprint <your record>`. The installer refuses any other key. See `custom/LINUX.md`, "First switch".
- **Later upgrades** are verified by the installed agent against its compiled-in keys. A downgrade or an edition change is refused.

## Rollback

- `install-custom.sh --rollback` restores the previous custom release and verifies it again.
- The hub's `install.sh --upgrade` returns the node to the official agent with collection off.

## Requirements

- OpenSSL 3 on the node for the first switch. Without it, run the checks on your own computer and pass `--manifest-sha256`.
- systemd or OpenRC.
