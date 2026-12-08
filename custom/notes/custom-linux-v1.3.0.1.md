First release of the **custom Linux agent edition** 1.3.0.1, built on the official agent **monitor-probe/agent v1.3.0**. Draft for review; not released, and no production key exists yet.

This is not the official agent. Nodes that do not need exposure monitoring keep the official agent and the hub's `install.sh`.

## What it is

- The upstream agent plus **opt-in exposure collection** for the hub's 暴露面监控: listening TCP and bound UDP endpoints, IPv4 and IPv6, from `/proc/net`, every 15 minutes. Off until root sets `MONITOR_EXPOSURE=1` on the node. No new privilege, capability, group or sudo rule; the same user, unit and sandbox as the official agent.
- Signed by the owner's offline Ed25519 key over a manifest that binds the name, edition, version, architecture and every file's SHA-256. Signing key id: `<key id>` (fingerprint, to compare with `custom/keys/<key id>.pem` at this tag).
- Verified on the node: the first switch with that public key from this repository, later upgrades by the installed agent itself. See `custom/LINUX.md`.
