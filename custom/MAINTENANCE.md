# Windows agent fork: maintenance

The full guide covers both forks and their coordination. It lives in the hub
repository:
https://github.com/AlanWalkBill123/monitor/blob/custom/custom/MAINTENANCE.md
(one-page version: `custom/QUICKSTART.md` there). What follows is specific to
this repository.

| | |
|---|---|
| Upstream | monitor-probe/agent; integrated baseline in `custom/UPSTREAM` (v1.3.0) |
| Fork adds | `src/windows/` (collector, service, entry point), `.cargo/config.toml` (Windows linking), `src/exposure/` (opt-in exposure collection; `off.rs` in the default build), `src/custom/` (the custom Linux edition, `--features custom-linux`), and a few `cfg` and "Enhanced fork" lines in `src/main.rs` |
| Releases | Windows: `custom-vX.Y.Z.N` (the executable, `sha256sums.txt`, a build-provenance attestation). Custom Linux edition: `custom-linux-vX.Y.Z.N` (two musl binaries, `install-custom.sh`, two signed manifests, attestations), released in two stages with offline signing: `custom/LINUX.md`. The official Linux agent is never rebuilt or republished. |
| Version | Windows reports `X.Y.Z.N` with N = `WINDOWS_REVISION` in `src/windows/mod.rs`; the custom Linux edition `X.Y.Z.N` with N = `LINUX_REVISION` in `src/custom/mod.rs`. Each `AGENT_VERSION` must agree with its revision; the release guards and unit tests check it. The two counters are independent. |

## Upstream sync

`custom-upstream-sync.yml` works as in the hub (daily at 04:23 UTC, plus on
demand):
- Its tests are this repository's `custom-ci`: Linux, with the e2e against the
  official hub; Windows, with unit tests, the service and permission test,
  traffic accuracy and virt.
- On a new upstream version, the sync resets `WINDOWS_REVISION`,
  `LINUX_REVISION` and both `AGENT_VERSION` concats to `1` (for example
  1.4.0.1).

After an integration reports ready:
1. **Against a real hub** (manual, because GITHUB_TOKEN cannot dispatch across
   repositories): in AlanWalkBill123/monitor, Actions → custom-windows-e2e →
   Run, with `agent_branch` set to the sync branch.
2. **Merge** into `custom` (`--ff-only`).
3. **Release:** write `custom/notes/custom-vX.Y.Z.N.md`, then Actions →
   custom-release (N = `WINDOWS_REVISION`) and approve. Windows builds are
   reproducible (`/Brepro`): the release exe matches the CI build of the same
   commit, so you can compare it with what you tested.
4. **Pin it in the hub:** `windows-agent.pin` = `<version> <tag> <sha256>` on a
   branch. Run custom-build and custom-windows-e2e there, merge, then release
   the hub.

## A Windows-only fix

1. Branch `fix/<name>` from `custom`.
2. Increase `WINDOWS_REVISION` and the `AGENT_VERSION` concat to N+1. This is
   the only manual version edit.
3. Push. custom-ci runs, including the service test.
4. Merge, release the agent, then pin it in the hub.

## A custom Linux edition release

Keys, signing, rotation and the release order: `custom/KEY-CEREMONY.md`.
See `custom/LINUX.md`, "Releasing": bump `LINUX_REVISION`, write
`custom/notes/custom-linux-vX.Y.Z.N.md`, merge, run `custom-linux-build`,
sign the two manifests offline, run `custom-linux-publish` and approve. To let
nodes without GitHub access fetch it through the hub, pin it in the hub's
`custom-linux-agent.pin`.

## Checks after any upstream merge

- `src/collect.rs` and `src/windows/collect.rs` must keep identical `Facts`
  and `Metrics`. A Windows unit test enforces this; a failure means upstream
  changed the wire format, and the Windows collector needs the same field.
- `src/main.rs` must keep its `cfg` lines (see "Enhanced fork" comments) and
  `run(args)`, including the exposure hooks in `session` (hello fields, the
  `exposure.wait()` branch, `capabilities.exposure`, `exposure.resync`).
- `cargo build` without features must still build the upstream agent
  unchanged in behaviour (`src/exposure/off.rs`); `custom-ci` builds and tests
  all three variants.
- `src/exposure/linux.rs` reads `/proc/net/*`'s column layout; a kernel or
  upstream change there fails its fixture tests.
- The inherited `release.yml` must stay unregistered or disabled, and the
  `block-upstream-release-tags` ruleset (`v*`) must stay active.
