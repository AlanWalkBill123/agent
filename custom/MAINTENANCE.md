# Windows agent fork: maintenance

The full guide covers both forks and their coordination. It lives in the hub
repository:
https://github.com/AlanWalkBill123/monitor/blob/custom/custom/MAINTENANCE.md
(one-page version: `custom/QUICKSTART.md` there). Project status, open
issues and the maintenance schedule for both repositories:
https://github.com/AlanWalkBill123/monitor/blob/custom/custom/HANDOVER.md.
What follows is specific to this repository.

| | |
|---|---|
| Upstream | monitor-probe/agent; integrated baseline in `custom/UPSTREAM` (v1.3.1) |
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

## After an upstream agent release (custom Linux edition)

Nothing here is automatic past step 4: no merge, no signature and no
publication happens without you.

1. **Detect.** `custom-upstream-sync` (daily, 04:23 UTC) finds the new stable
   upstream tag. If no `schedule` run shows in the Actions history for a
   day, GitHub has switched the repository's workflows off: re-enable them on
   the Actions page (the settings API keeps saying "enabled").
2. **Candidate.** It merges the tag into `sync/<tag>-<sha>` and resets
   `LINUX_REVISION`, `WINDOWS_REVISION` and both `AGENT_VERSION` concats to 1,
   so 1.3.0.N becomes 1.4.0.1 (ordered after every 1.3.0.N; unit-tested,
   major, minor and patch alike). An upstream pre-release version is not four
   numbers and fails the build rather than being ordered somewhere.
3. **Preserved by construction.** `custom/` (keys, notes, docs) does not exist
   upstream; `src/exposure/`, `src/custom/` and `src/windows/` are fork files;
   the hooks in `src/main.rs` are listed below. Production keys stay in
   `custom/keys/`; "Production keys as built" checks every build.
4. **Tests.** The sync dispatches `custom-ci`: unit tests of all three builds,
   the official-equivalent default build, the custom Linux lifecycle
   (`test-edition.sh`, Ubuntu amd64 and arm64, Debian 13 in 96 MB, Alpine
   OpenRC, LXC time-boxed), the bootstrap's keys, Windows. In the hub, run
   custom-ci on a branch of the same name for the lifecycle against a real
   hub (`custom-lifecycle-e2e.sh`) and the exposure e2e.
5. **Prepare the custom version** on the sync branch or right after it: if
   custom-ci warned that the embedded official installer differs from the
   hub's `install.sh`, re-embed it --
   `scripts/custom-linux/embed-official.sh <hub>/install.sh` -- once the hub
   has integrated that upstream `install.sh` (the embedded copy must be what
   the hub ships). Write `custom/notes/custom-linux-vX.Y.Z.1.md`, review, and
   merge (`--ff-only`).

   **Which hub the warning compares with.** custom-ci's check "the embedded
   official installer differs from the hub's install.sh" reads `install.sh`
   from the hub's **`custom` branch**, once per architecture job (so it
   appears twice). While the hub's upstream integration is still on its sync
   branch, `custom` holds the old upstream installer, and an agent that has
   already embedded the new one warns until the hub is merged. That is the
   expected order (agent first, then the hub with the new pins): compare the
   embedded copy with the hub **candidate's** `install.sh` instead, and never
   re-embed the old one. Example, 2026-12-13: embedded `ac895c9e…` (upstream
   v1.6.1, byte-identical to the hub candidate `sync/v1.6.1-v1.3.1`); hub
   `custom` still `531df08d…` (v1.6.0).
   ```sh
   awk "/^\tcat <<'MONITOR_OFFICIAL_INSTALL_SH'/{f=1;next} /^MONITOR_OFFICIAL_INSTALL_SH\$/{f=0} f" \
     scripts/custom-linux/install-custom.sh | sha256sum
   git -C ../monitor show origin/<hub candidate branch>:install.sh | sha256sum
   ```
6. **Build both architectures:** Actions → `custom-linux-build` (current key).
7. **Sign offline** with your own signing script (KEY-CEREMONY §6.2):
   only the two manifests go to the signing machine, only the two signatures
   come back.
8. **Publish:** Actions → `custom-linux-publish` with the run id and the two
   signatures; it re-verifies everything and waits for your approval in the
   protected `release` environment.

Then:
- **Nodes that reach GitHub** can update at once, without a hub release:
  the update page's 「Linux 增强版」 tab, source GitHub, shows the new version
  as soon as it is published (`custom-linux-v*`, stable releases only).
- **The hub's relay** serves only the release in `custom-linux-agent.pin`,
  compiled into the hub: nodes that use it (no GitHub access, IPv6-only)
  get the new version with the next hub release that pins it -- custom-build
  re-verifies the pinned files, signatures and provenance.
- **The bootstrap** changes only with the keys or its own revision; a
  release with the same keys needs no new bootstrap.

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
