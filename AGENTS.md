# Monitor Agent — enhanced fork: rules for AI agents and contributors

This repository is a **lightweight fork** of the upstream Monitor Agent
(`monitor-probe/agent`). Its only purpose is to add **native Windows support**
while tracking upstream closely.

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

- **The Linux build must stay byte-for-byte equivalent in behaviour.** Do not
  change Linux collection, the protocol, or the Linux release and signing
  process.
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

## Versioning

| Thing | Format | Example |
|---|---|---|
| `Cargo.toml` version | Valid SemVer, unchanged upstream | `1.3.0` |
| Reported `agent_version` (Windows) | Digits and dots only, so the hub's `behind()` comparison works | `1.3.0.1` |
| Git tag (Windows release) | `custom-v<upstream>.<n>` | `custom-v1.3.0.1` |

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
cargo check --target x86_64-pc-windows-msvc   # once Windows support exists
```
