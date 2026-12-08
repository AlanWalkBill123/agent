# Monitor Agent — enhanced fork: rules for AI agents and contributors

This repository is a **lightweight fork** of the upstream Monitor Agent
(`monitor-probe/agent`). It adds **native Windows support** and, since
Phase 11, an optional **custom Linux edition** with opt-in exposure
collection (`custom/LINUX.md`), while tracking upstream closely.

## Branches

| Branch | Purpose | Rules |
|---|---|---|
| `main` | Clean mirror of `upstream/main` | Fast-forward from upstream only. **Never commit fork changes here.** |
| `custom` | Enhanced version (default branch) | Receives reviewed merges only. Never force-push. |
| `feat/*`, `fix/*`, `sync/*` | Temporary work and upstream-integration branches | Merge into `custom` after tests pass. |

## Start here (every session)

1. Read `custom/MAINTENANCE.md` here, and the full guide it links to in the
   hub repository.
2. Get up to date and check the baseline:
   `git fetch origin && git switch custom && git pull --ff-only && cat custom/UPSTREAM`
3. Work on a `feat/*` or `fix/*` branch. Never commit on `main`, and never
   force-push. custom-ci (Linux and Windows) must pass before merging into
   `custom`.
4. Releases go only through `custom-release` and the owner's approval. A new
   release must be pinned in the hub before the hub can ship it.

## Hard rules

- **The default Linux build must stay equivalent in behaviour to upstream.**
  Without features it compiles `src/exposure/off.rs` and nothing of the
  custom edition. Do not change Linux collection, the protocol, or the
  official Linux release and signing process.
- The custom Linux edition (`--features custom-linux`) is separate in name
  (`monitor-agent-custom-*`), tags (`custom-linux-v*`), version
  (`LINUX_REVISION`), keys (`custom/keys/`) and route. It adds no privilege,
  capability, group, sudo rule or helper, never updates itself, and never
  collects unless root enabled it on the node (`MONITOR_EXPOSURE=1`).
- Exposure collection reports endpoints and collection metadata only: never
  process names, PIDs, users, command lines, remote addresses, environment or
  files. Missing or failed collection is reported as such, never as no ports.
- Never commit a private key, generate production keys, or accept a test key
  in a production build (`test-keys` is its own edition). The owner signs
  releases offline; see `custom/LINUX.md`.
- Put Windows code in **new files** behind `#[cfg(windows)]`, under
  `src/windows/`. Keep edits to upstream files minimal.
- Windows-only dependencies go under
  `[target.'cfg(windows)'.dependencies]`.
- `reference-windows` (a third-party MIT project) is a **technical reference
  only**. Keep its copyright and licence notice wherever code is adapted from
  it, and never push to it.
- Do not treat suspected issues as facts. For example, possible traffic double
  counting across NDIS filter interfaces must be **tested** on a Windows runner.

## Windows service security

- The service runs as **LocalService**, never LocalSystem.
- Do not elevate the service because a metric cannot be collected. Report the
  limitation instead.
- Binaries live under `%ProgramFiles%\…` with explicit ACLs: Administrators and
  SYSTEM get full control, and Users get read and execute only.
- Config and data live in a separate protected directory. The token is readable
  only by Administrators, SYSTEM, and the service SID.
- Guard against unquoted service paths, DLL search-order hijacking, directory
  replacement, and insecure upgrades.
- The installer verifies the executable against a pinned SHA-256 delivered by
  the authenticated hub. Do not disable TLS verification or permanently change
  the PowerShell execution policy.

## Windows code map

- `src/windows/collect.rs`: the collector. Its wire structs must match
  `src/collect.rs`; a test enforces this.
- `src/windows/mod.rs`: command dispatch, the service runtime and the log.
  `WINDOWS_REVISION` and `AGENT_VERSION` must agree.
- `src/windows/service.rs`: install, upgrade, uninstall, ACLs and config.
- `scripts/windows-service-test.ps1`: the CI service test.
- `custom/WINDOWS.md`: metric definitions, the security model, limitations,
  and acceptance on a VPS.
- `THIRD_PARTY_NOTICES.md`: attribution for code adapted from
  monitor-agent-win (MIT).
- A repository ruleset blocks creating `v*` tags, so the inherited
  `release.yml` cannot be triggered by a tag. Do not remove it. Its remaining
  trigger is a deliberate manual dispatch, which fails without the
  `AGENT_SIGNING_KEY` secret this fork does not have. Disable the workflow
  once GitHub registers it.

## Custom Linux edition code map (Phase 11)

- `src/exposure/mod.rs`: the protocol side (snapshot, fresh, resync, limits,
  digest); `linux.rs` the `/proc/net` collector; `off.rs` the default build's
  stand-in; `src/windows/exposure.rs` the Windows collector.
- `src/custom/mod.rs`: edition, `LINUX_REVISION`, commands;
  `src/custom/release.rs`: manifests, keys, node-side verification.
- `scripts/custom-linux/`: `install-custom.sh` (shipped, signed), `release.sh`,
  `ci-build.sh`, `test-edition.sh` (CI only, as root on disposable runners).
- Workflows: `custom-linux-build.yml` (stage 1, attests, no publishing),
  `custom-linux-publish.yml` (stage 3, protected `release` environment).

## Versioning

| Thing | Format | Example |
|---|---|---|
| `Cargo.toml` version | Valid SemVer, unchanged upstream | `1.3.0` |
| Reported `agent_version` (Windows) | Digits and dots only, so the hub's `behind()` comparison works | `1.3.0.1` |
| Git tag (Windows release) | `custom-v<upstream>.<n>` | `custom-v1.3.0.1` |
| Reported `agent_version` (custom Linux) | upstream + `LINUX_REVISION` | `1.3.0.1` |
| Git tag (custom Linux release) | `custom-linux-v<upstream>.<n>` | `custom-linux-v1.3.0.1` |

Never push upstream-style `v*` tags. The inherited `release.yml` is disabled in
this fork and must stay disabled.

## GitHub Actions and releases

- Fork workflows use their own filenames: `custom-*.yml`.
- Publishing a release or pushing a release tag requires explicit owner
  approval each time.
- Do not push to the upstream repositories. Do not force-push.
- Do not put secrets, tokens, or production addresses in the repository or in
  logs.

## Local checks

```sh
cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo clippy --all-targets --features custom-linux -- -D warnings && cargo test --features custom-linux
cargo check --target x86_64-pc-windows-msvc   # once Windows support exists
```
