# Custom Linux agent edition

An optional Linux build of this fork: the upstream agent plus opt-in
exposure collection (`src/exposure/`). It exists beside the official agent and
never replaces it by itself. Nodes that do not need exposure monitoring keep
the official agent, installed and upgraded by the hub's `install.sh` exactly as
before.

| | Official Linux agent | Custom Linux edition |
|---|---|---|
| Built by | monitor-probe/agent `release.yml` | this fork, `custom-linux-build` + `custom-linux-publish` |
| Artifact | `monitor-agent-<arch>-unknown-linux-musl` | `monitor-agent-custom-<arch>-unknown-linux-musl` |
| Tag | `v1.3.0` (upstream) | `custom-linux-v1.3.0.N` |
| Reported version | `1.3.0` | `1.3.0.N` (`LINUX_REVISION` in `src/custom/mod.rs`) |
| Edition in the hello | none | `custom-linux` (admin-only on the hub) |
| Signed by | upstream's `AGENT_SIGNING_KEY` over the binary | the owner's offline Ed25519 key over a manifest |
| Verified by | the hub, before relaying | the node itself, before installing |
| Hub route | `/agent/{arch}` | `/agent/custom/<file>` (pinned relay, optional) |
| Installed by | `curl <hub>/install.sh \| sh` (the panel's 「Linux」 tab) | the hub's one command (the 「Linux 增强版」 tab), or the owner's own bootstrap (独立可信安装); then `install-custom.sh` from the verified release |
| Service | `monitor-agent`, user `monitor-agent`, the unit `install.sh` writes | the same service, user, unit and sandbox, untouched |

The default build of this repository (`cargo build`, no features) is
unchanged: it compiles `src/exposure/off.rs`, which does nothing.

## What it adds, and what it does not

- Listening TCP and unconnected bound UDP endpoints, IPv4 and IPv6, read from
  `/proc/net/{tcp,tcp6,udp,udp6}` through a fixed 64 KiB buffer. No external
  command, no process lookup, no new privilege, capability, group or sudo rule.
- Reported: protocol, local address, port, number of sockets, whether a UDP
  port is in the ephemeral range, and how the collection went. Never process
  names, PIDs, users, command lines, remote addresses, environment, files.
- Every 15 minutes; one full snapshot per connection and per change, a short
  `exposure.fresh` otherwise. At most 1,024 endpoints (59 KiB at worst, inside
  the 64 KiB frame); collection stops after 2 s and is then marked partial.
- **Only root on the node switches it on.** Choosing Linux 增强版 and running
  its installation locally is that choice: a fresh install, or the official
  agent replaced, comes up with collection on. Upgrades and reinstalls keep
  whatever the node has; `--exposure off` turns it off. The hub can neither
  switch it on nor change what is collected; the agent sends nothing to a hub
  that does not announce `capabilities.exposure`.
- No self-update, no download code. The service account cannot write its
  binary. Upgrades are run by root, locally, through `install-custom.sh`.

### Collection outcomes

| Status | Meaning | Hub treatment |
|---|---|---|
| `ok` | every table read whole, namespace identified, own hub connection found | complete: may establish a disappearance |
| `partial` | endpoint cap, time limit or a malformed row | what is listed exists; nothing else concluded |
| `denied` | a table refused (EACCES) | unknown |
| `unsupported` | `/proc/net/tcp` absent (e.g. `ProcSubset=pid`) | unknown, never "no ports" |
| `failed` | another read error | unknown |
| `scope_unknown` | the agent's own connection is not in the tables: another namespace | unknown |

IPv6 tables absent while IPv4 is present means IPv6 is disabled (`absent`),
not a failure.

## Switching collection on and off (root, on the node)

```sh
sudo sh /opt/monitor/custom/current/install-custom.sh --exposure on
sudo sh /opt/monitor/custom/current/install-custom.sh --exposure off
sudo sh /opt/monitor/custom/current/install-custom.sh --status
```

This rewrites `MONITOR_EXPOSURE=1` in the root-only `/opt/monitor/agent.env`
(kept 0600) and restarts the service. By hand: add or remove that line and
`systemctl restart monitor-agent` (OpenRC: `rc-service monitor-agent
restart`). Switching off is recorded on the hub as 未开启; what was seen is
kept and nothing is taken as closed. `monitor-agent exposure-check` prints one
collection without sending it.

The official installer's `--upgrade` rewrites `agent.env` without the line:
a node switched back to the official agent has collection off, as it must.

## Trust chain

```
owner's offline key ──signs──► manifest ──binds──► name, edition, version, arch,
                                                    size + SHA-256 of the binary
                                                    and of install-custom.sh
custom-linux-build ──attests (GitHub build provenance)──► every file
node ──verifies──► signature with a key it already has, then every file
```

- **Keys.** Ed25519. The public keys live in `custom/keys/release.keys`
  (raw hex, `current` / `next`) and as `custom/keys/<key id>.pem`. A key id
  is the first 16 hex digits of SHA-256 of the raw public key. Production
  builds compile in `release.keys` and nothing else.
- **Test keys** exist only in CI and local tests: `--features test-keys`
  takes throwaway public keys from `MONITOR_TEST_RELEASE_KEYS` at build time
  and reports the edition `custom-linux-test`. A production binary has no
  test key and refuses that edition; a test binary refuses `custom-linux`.
- **What a node checks** (`monitor-agent verify-release <manifest>`, and the
  installer): the signature is 64 bytes and made by a compiled-in key; the
  manifest is in canonical form and names that key; name
  `monitor-agent-custom`, edition, this machine's architecture; version not
  below the installed one unless `--allow-downgrade`; both files present with
  the exact size and SHA-256; the binary is an ELF for this machine. Then the
  new binary must accept its own release with its own keys, so a release can
  never lock a node out of its next upgrade.
- **The hub never carries a key.** It may relay the files
  (`/agent/custom/<file>`, refusing anything but the release pinned in
  `custom-linux-agent.pin`), but a node accepts only what its own keys
  verify. A compromised hub can withhold a release; it cannot make a node
  install one -- except through the one command below, which trusts the hub
  for a first install exactly as the official `install.sh` does. The
  independent bootstrap and every update run only what the node's own
  keys have verified.

## Two ways to install

| | One command (default, hub custom.10 and later) | Independent bootstrap (独立可信安装) |
|---|---|---|
| Where | the 「Linux 增强版」 tab's command | the owner's saved bootstrap, with the tab's data line |
| What runs first | the hub's `oneclick.sh`, rendered with the release pinned in the hub and checked against the SHA-256 in the command | the bootstrap the owner saved and verified once |
| Trust anchor for a first install | the pinned manifest SHA-256 the hub states (the hub is trusted, as for `install.sh`) | the public keys in the owner's bootstrap |
| On a machine that already runs Linux 增强版 | the installed agent verifies the release first; the hub cannot overrule it | the same |
| Needs | curl and standard tools; **no OpenSSL** (hub custom.11 and later; custom.10 needed OpenSSL 3) | curl, sha256sum, **OpenSSL 3** |
| Version | only the hub's pinned version | any published version (`version=`) |

The one command checks, in order, each step only after the previous one
passed: the line; a root-only staging directory under `/opt/monitor`; the
download (hub relay or GitHub); the manifest against the pinned SHA-256, its
layout and both files; an installed Linux 增强版 agent's own `verify-release`;
the downloaded agent's `verify-release` (signature with the release's keys);
then the downloaded installer with `--first-install --manifest-sha256`, which
checks everything again. The hub side is described in the hub repository,
`custom/MAINTENANCE.md`, "One command". A newer release than the pin is
reached with the update command, which the installed agent verifies.

The rest of this section describes the independent bootstrap.

## Linux 增强版引导脚本

The bootstrap (`scripts/custom-linux/bootstrap.sh`) is the independent trust
for a first install. It is a fixed text the owner keeps, for example as a
Termius snippet, and runs as root on a VPS. It holds:

- both production public keys with their full fingerprints (`KEYS`);
- the code that downloads one release, checks it, and only then runs its
  installer.

**Saving it, once.** Take it from this repository at a release tag, read it,
and compare both fingerprints in `KEYS` with your own key-ceremony record.
Record its SHA-256 next to them; custom-ci prints it, and every release's
notes name it. It changes only when the keys rotate or the bootstrap itself
is revised (`bootstrap 1` in its first line).

**Using it.** The panel's 「Linux 增强版」 tab shows the data line under 独立可信安装 (collapsed):

```
monitor-enhanced server=https://hub.example.com token=<token> source=hub version=1.3.0.2 [interval=N] [iface=LIST]
```

Run the saved bootstrap on the VPS; it asks for that line; paste it. The line
is data: each word is checked against a fixed pattern (`token` is letters and
digits, `server` a scheme, host and port, `version` four numbers) and none of
it is executed. Then the bootstrap:

1. checks it runs as root with curl, sha256sum and OpenSSL 3 or later;
2. refuses to move a machine that already holds another node's token unless
   you type `yes` (the line itself never says so);
3. downloads the four files from the source the line names (the hub's relay,
   or the GitHub release of that version);
4. checks the manifest: the canonical ten-line layout with exactly one
   binary entry for this machine and one installer entry (a duplicated,
   missing or extra entry is refused), name, edition `custom-linux`, this
   machine's architecture, the version the line asked for;
5. picks the key the manifest names from `KEYS` -- a key not in the
   bootstrap is refused -- checks it against its own fingerprint, and
   verifies the Ed25519 signature;
6. checks both files' sizes and SHA-256 against the signed manifest;
7. if Linux 增强版 is already installed, has **the installed agent** verify
   the release as well (`monitor-agent verify-release`: its own compiled-in
   keys, its downgrade rule). An older bootstrap that still holds a key the
   installed agent no longer trusts cannot get past it; a refusal or a
   failure of that check stops everything;
8. only now runs the verified `install-custom.sh` (with `--first-install
   --trust-key --fingerprint`, and no input), which checks all of it again
   from a private copy before changing anything.

**What else is in the terminal is discarded.** After reading the line, before
and after its one question, and on exit (also after Ctrl-C or termination),
the bootstrap reads and throws away whatever else is waiting in the
terminal's input -- the rest of a multi-line paste, something typed
meanwhile -- and says how many bytes it dropped; it then restores the
terminal's settings exactly as they were before the prompt. This is a
precaution, not a security boundary: it stops reading once the terminal has
been quiet for 0.3 s, and input that arrives after the bootstrap has ended
(a slow connection delivering the end of a paste late, typing after it
returns) goes to the shell as usual. Paste one line at the prompt, and look
at the clipboard before pasting into a root shell.

**Token handling, and its limits.**
- The token is in the line you paste, so the terminal shows it, and it ends
  up wherever the terminal keeps its screen: Termius scrollback and session
  logs, the clipboard and any clipboard history. The official 「Linux」
  command has the same property.
- The bootstrap writes it to a 0600 file inside its own 0700 temporary
  directory (`mktemp -d`), which is removed on exit, including Ctrl-C,
  hang-up and termination. **SIGKILL, a crash or a power loss cannot run any
  cleanup**: the directory then stays in `/tmp` (root-only) until the
  system's tmp cleaning or a reboot removes it.
- For a fresh install or a token change, the embedded official installer
  receives it as `--token` on its command line, exactly as the official
  command does: for those few seconds, other local users can see it in the
  process list (`ps`). On a VPS with other users, prefer installing before
  adding them.
- While the agent is being replaced, the installer keeps a root-only copy of
  `agent.env` (which holds the token) in `/opt/monitor/.custom-txn`; it is
  removed when the install completes, and a run killed outright leaves it
  for the next run's recovery to restore and remove.
- The token is never written to a log, and refusals show at most its last
  four characters.

**What the hub can and cannot do here.** The hub provides the line and,
when chosen, relays the files. A compromised hub could show a wrong line
(another server, a version it does not have) or serve other files; the
bootstrap would refuse them, because nothing but a release signed by a key
in the bootstrap is ever executed. What the hub must never provide is the
bootstrap itself: a root command copied from a compromised hub could skip
every check, whatever fingerprint it displays. The panel therefore shows only
the line and points here.

### Updating the bootstrap (key rotation, revocation, compromise)

The bootstrap trusts exactly the keys in its `KEYS` block, so it changes
whenever `custom/keys/release.keys` does; custom-ci refuses a bootstrap that
differs from `release.keys`. Keys `A` (current), `B` (next), `C` a new one:

| Event | `release.keys` after | Old snippet {A, B} | What you do |
|---|---|---|---|
| **Planned rotation** | {B current, C next}; release N signed with B | still installs N and every release signed with B | Replace the snippet when N is published, before any release is signed with C (the old one would refuse it). No hurry otherwise. |
| **`A` lost** (not exposed) | as a rotation | as a rotation | As a rotation. |
| **`A` possibly compromised** | {B current, C next}, A removed; N+1 signed with B | **still trusts A**: someone holding A could sign files it would install on a fresh VPS | Replace the snippet **at once**, before any new install, and delete every copy of the old one (Termius syncs snippets: delete it there too). Installed nodes are not at risk from the snippet: they verify updates with their compiled-in keys, which drop A with N+1. |
| **Both keys compromised or lost** | a new pair {D, E} | refuses every new release (safe, but stops new installs) | Replace the snippet with the new one; re-bootstrap installed nodes as described under "Rotation, revocation and compromise". |
| **The bootstrap itself revised** (same keys) | unchanged | keeps working | Replace it when convenient; the first line's `bootstrap N` tells versions apart. |

Each time, as when you first saved it: take `scripts/custom-linux/bootstrap.sh`
from the release tag that ships the new keys, read it, compare **every**
fingerprint in `KEYS` with your own ceremony record (the new key's from the
new ceremony), check that a removed key is gone, record the new SHA-256
(custom-ci prints it) beside your fingerprints, replace the saved snippet,
and delete the old one. Never accept a bootstrap whose `KEYS` you have not
compared yourself, whatever the hub or a page shows.

**Without OpenSSL 3** on the node (some minimal images): install it
(`apt-get install -y openssl`, `apk add openssl`), or verify on another
machine and run the installer with `--first-install --manifest-sha256 <hex>`
(below). Nothing is installed without one of the two.

## Installing, switching and updating

One installation command per edition; what it does depends on the machine:

| On the machine | 「Linux」 tab (official `install.sh`) | 「Linux 增强版」 tab (one command, or bootstrap + line) |
|---|---|---|
| no agent | installs the official agent | installs Linux 增强版, collection **on** |
| official agent | reinstalls or updates it | replaces it with Linux 增强版, collection **on** |
| Linux 增强版 | replaces it with the official agent, collection stops | reinstalls or updates it, collection **kept** |

In every case the node, its token, interval, interface rules, the service
user and the sandbox stay as they are, unless the panel's command carries a
newly issued token or a changed interval or interface list. A run that finds
nothing to change says so and does not restart the agent.

- **Fresh install.** `install-custom.sh` runs the official installer
  embedded in it -- the hub's `install.sh`, byte for byte, checked against
  its SHA-256, inside the signed file -- with `--binary` and the verified
  custom binary. No installer is downloaded from the hub, and no official
  binary is installed first. If anything fails, the install is removed again:
  no half-installed agent, no new node (the token already belonged to one).
- **Replacing the official agent.** The binary is swapped and
  `MONITOR_EXPOSURE=1` added; the env file, the unit and the user are not
  touched. With a new token, interval or interface list, the embedded
  official installer rewrites them, as a reinstall from the panel would.
- **Back to the official agent.** The 「Linux」 tab's command, unchanged:
  `install.sh` installs the official binary and rewrites `agent.env` without
  `MONITOR_EXPOSURE`. The hub shows the node as 不支持, keeps what was seen
  and the baseline, and never reads the switch as ports closing.
- **Identity.** A machine reporting to another hub is never moved: uninstall
  it first. Another node's token is applied only when confirmed.

### Update (the update page's 「Linux 增强版」 tab)

```sh
if [ -f /opt/monitor/custom/current/install-custom.sh ]; then sh /opt/monitor/custom/current/install-custom.sh --upgrade --from hub --version 1.3.0.2; else echo '…'; fi
```

It runs only the installer already on the machine (verified when it was
installed). That installer downloads the release into a private directory,
has the **installed agent** verify it with the keys compiled into it --
signature, edition, architecture, both files, no downgrade -- and only then
runs the new release's installer, which verifies again. Collection stays as
it is. Already on that version: it says so and exits 0, nothing restarted.
On a machine without Linux 增强版 it refuses and points to the installation
command: an update never switches editions. `--from github --version V`
fetches from the GitHub release instead; `--dry-run` checks everything and
changes nothing.

Nodes installed by the 1.3.0.1 installer keep that installer, which has no
`--upgrade`: update them once through the installation command (the bootstrap
and the line); from then on the update command works.

### Rollback

`install-custom.sh` keeps the current and the previous release under
`/opt/monitor/custom/{current,previous}` (root-only).

```sh
sh /opt/monitor/custom/current/install-custom.sh --rollback   # previous custom release, re-verified
sh ./install-custom.sh --allow-downgrade                      # any older signed release, explicitly
```

A downgrade is refused unless `--rollback` or `--allow-downgrade` is given;
either way the signature and every file are verified.

### What the installer guarantees

- **Order.** Nothing is executed before its signature and hashes are checked
  (by the bootstrap and again by the installer for a first install; by the
  installed agent for an update).
- **The official sandbox, unchanged.** Before changing an installed agent,
  the unit must carry `User=monitor-agent`, `NoNewPrivileges=yes`,
  `ProtectSystem=strict` and `ProtectHome=yes`, and `PrivateDevices=yes`
  wherever systemd holds CAP_SYS_ADMIN. Since upstream v1.6.1 the official
  `install.sh` leaves its seccomp directives (`RestrictSUIDSGID=`,
  `PrivateDevices=`, `RestrictAddressFamilies=`) out where systemd lacks
  that capability, as in unprivileged containers; the installer applies the
  same test, so it never asks for more than the official agent gets, nor
  accepts less.
- **One run at a time.** A lock (`/run/monitor-agent-custom.lock`); a lock
  left by a run that died is taken over.
- **Interrupted runs.** Before stopping the agent the installer saves the
  binary, env file and service definition in `/opt/monitor/.custom-txn`. A
  later run that finds it puts them back first; an unfinished fresh install
  is removed; an interrupted rotation of the kept releases is completed.
- **Health.** The service must be running and report the new version, or the
  previous binary and configuration are restored and restarted. The agent's
  `connected to` line is then awaited for 60 s
  (`MONITOR_CONNECT_WAIT`); without it the install stands and the installer
  exits 3, saying the connection is unconfirmed: a hub being upgraded or a
  network away is not a broken install.
- **Exit status.** 0 done or nothing to do; 1 failed, previous state back;
  3 connection unconfirmed; 4 refused before anything changed.

### Without the bootstrap (manual, or without OpenSSL 3 on the node)

```sh
# as root, in an empty root-owned directory
umask 077; cd "$(mktemp -d)"
V=1.3.0.2; ARCH=$(uname -m)   # x86_64 or aarch64
B=https://github.com/AlanWalkBill123/agent/releases/download/custom-linux-v$V
M=monitor-agent-custom-$ARCH.manifest
for f in monitor-agent-custom-$ARCH-unknown-linux-musl $M $M.sig install-custom.sh; do curl -fsSLO "$B/$f"; done
# release.pem: the public key file from YOUR ceremony record; FP: its fingerprint as YOU wrote it down.
FP=<64 hex digits from your record>
[ "$(openssl pkey -pubin -in release.pem -outform DER | tail -c 32 | sha256sum | cut -d' ' -f1)" = "$FP" ] && echo "key matches the record"
openssl pkeyutl -verify -pubin -inkey release.pem -rawin -in $M -sigfile $M.sig     # "Signature Verified Successfully"
sed -n 's/^file //p' $M | while read -r f size sha; do echo "$sha  $f"; done | sha256sum -c -   # both files OK
sh ./install-custom.sh --first-install --trust-key release.pem --fingerprint "$FP" [--server URL --token-file F]
```

Without OpenSSL 3 on the node: run the same checks on your own computer
(`shasum -a 256` on macOS), note `sha256sum $M`, copy the four files over,
and run `install-custom.sh --first-install --manifest-sha256 <hex>`.

Optional provenance check on any machine with `gh`:
`gh attestation verify <file> --repo AlanWalkBill123/agent --signer-workflow AlanWalkBill123/agent/.github/workflows/custom-linux-build.yml`.

## Releasing (two stages, offline signing between)

1. **Prepare** on a branch: bump `LINUX_REVISION` and the `AGENT_VERSION`
   concat in `src/custom/mod.rs`, write `custom/notes/custom-linux-vX.Y.Z.N.md`
   (with the key fingerprint), merge into `custom`.
2. **Build:** Actions → `custom-linux-build` → Run on `custom` with the
   number, the tag typed out, and `current` (or `next` during a rotation). It
   reruns the full `custom-ci`, builds both musl binaries with `cross` (as
   upstream builds the official agent), checks that the x86_64 binary reports
   the version and carries the production key, writes the two unsigned
   manifests and `sha256sums.txt`, attests every file, and keeps them as the
   artifact `custom-linux-release` (30 days). Nothing is published.
3. **Review and sign, offline** (the owner; the full, checked procedure is
   `custom/KEY-CEREMONY.md` §6, which also checks the source commit):
   ```sh
   gh run download <run id> -R AlanWalkBill123/agent -n custom-linux-release -D rel
   cd rel && sha256sum -c sha256sums.txt
   for f in monitor-agent-custom-* install-custom.sh; do
     gh attestation verify "$f" -R AlanWalkBill123/agent \
       --signer-workflow AlanWalkBill123/agent/.github/workflows/custom-linux-build.yml; done
   cat monitor-agent-custom-x86_64.manifest monitor-agent-custom-aarch64.manifest   # read them
   # on the offline machine holding the key:
   for a in x86_64 aarch64; do
     openssl pkeyutl -sign -inkey release-current.key -rawin \
       -in monitor-agent-custom-$a.manifest -out monitor-agent-custom-$a.manifest.sig
     base64 -w0 monitor-agent-custom-$a.manifest.sig; echo
   done
   ```
   Only the two manifests travel to the offline machine; only the two
   signatures (public data) come back.
4. **Publish:** Actions → `custom-linux-publish` → Run on `custom` with the
   build run id, the tag, and the two base64 signatures. Its `verify` job
   checks that the run is a successful `custom-linux-build` of `custom`, every
   file's provenance attestation, the signatures with the key listed at the
   build commit (`release.sh verify`), and that the release's own x86_64 binary
   accepts it. `publish` then waits for approval in the protected `release`
   environment and creates `custom-linux-vX.Y.Z.N` at the build commit with
   exactly those files.
5. **Relay (optional):** pin it in the hub's `custom-linux-agent.pin`
   (version, tag, and the two manifests' SHA-256) and release the hub.

**Retries.** A publish may be rerun with the same build run id, the same
unchanged artifact and the same signatures; nothing is rebuilt or re-signed.
A different build, or different signed files, under a version already signed
is never allowed: bump `LINUX_REVISION` instead (`custom/KEY-CEREMONY.md` §6.4).

**Fixes made during the first release (custom-linux-v1.3.0.1, 2026-12-08).**
Neither changed the signed files or weakened a check:
- `custom-linux-build` (`7b634b6`): both architectures are built in one job,
  and the aarch64 `cross` container ran build scripts the x86_64 container had
  left in the shared `target/` (they needed a newer glibc). The target
  directory is now cleaned before each architecture, the fresh state upstream
  gets from one job per target. The failed run (48088623849) produced nothing;
  the release was built by run 48091861750.
- `custom-linux-publish` (`2856933`): GitHub runs `bash` steps with
  `-eo pipefail`, under which the key lookup (`while … | grep -q found`)
  failed unless the signing key was the last line of `release.keys`, so run
  48099981814 refused valid signatures. The lookup is now a plain loop with a
  flag. Run 48101689859 then published the same build with the same
  signatures, as the retry rule above allows.

## Setting up the production keys (owner, once)

The full procedure, with tool requirements, backups, the public files to
hand over, signing, rotation, release order and acceptance tests, is
`custom/KEY-CEREMONY.md`. In short:

On an offline machine (or one you trust and then disconnect), with OpenSSL 3:

```sh
umask 077
openssl genpkey -algorithm ed25519 -out release-current.key
openssl genpkey -algorithm ed25519 -out release-next.key
for k in current next; do
  openssl pkey -in release-$k.key -pubout -out release-$k.pub.pem
  echo "$k: $(openssl pkey -pubin -in release-$k.pub.pem -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')"
done
```

- Keep both private keys encrypted (e.g. `openssl pkey -aes256`, or an
  encrypted volume) with an offline backup of each, in separate places. The
  `next` key is used only for a rotation.
- Never put a private key on GitHub, the development VPS, a hub, a node, or in
  a conversation. Only public keys go into the repository.
- Then, on a branch: add both hex keys to `custom/keys/release.keys` with
  their roles and the date, add each public key as
  `custom/keys/<key id>.pem`, publish the two key ids in the release notes,
  and merge. Releases built before that carry no key and verify nothing.

## Rotation, revocation and compromise

- **Planned rotation:** release N is built with `key: next` and signed with
  the next key, which every node already trusts. Release N lists the old next
  key as `current` and a newly generated key as `next`; the old current key is
  retired (removed from `release.keys`) from N on. Nodes on N−1 accept N.
- **Current key compromised:** sign the next release with `next`, remove the
  compromised key from `release.keys`, publish an advisory naming its id.
  Nodes that have not upgraded still trust it, but only for upgrades run by
  root (there is no auto-update), so an attacker also needs an operator to
  install their files: tell operators to install only the new release and to
  check the key id the installer prints.
- **Both keys compromised, or lost:** generate a new pair, release with it,
  and re-bootstrap every node through the first-switch procedure with the new
  public key from the repository (`--first-install --trust-key`). The
  installed edition would refuse the new key; that is the intended worst case.
- **The bootstrap follows the keys:** see "Updating the bootstrap" above. On
  a suspected compromise the old snippet must be replaced and deleted at
  once, because it still trusts the compromised key.
- **Revoking a release** (a bad build): publish a higher version; nodes
  never accept a lower one without `--allow-downgrade`. A GitHub release can be
  deleted, but nodes that saved its files can still install them as a
  downgrade, so the advisory names the version.

## Tests

- Unit tests (`cargo test --features custom-linux`, and `--features test-keys`):
  manifest parsing, every refusal, downgrade rules, the key file, the
  collector against fixtures and the real tables, the 64 KiB bound.
- `custom-ci` job `custom-linux` (amd64 and arm64 runners, as root):
  `scripts/custom-linux/test-edition.sh` runs the whole lifecycle through the
  bootstrap (holding a throwaway key) and a local stand-in for the relay:
  fresh install; the same command again (nothing changed, no restart);
  custom → official → custom, twice more; update, up-to-date update, rollback
  and back; exposure off kept by update and reinstall, on kept by rollback;
  downgrades refused; another token only when confirmed, another hub never;
  a node installed by the 1.3.0.1 installer updated through the installation
  command; every refusal (key not in the bootstrap, forged key id,
  substituted key or fingerprint in the bootstrap, altered binary, altered
  installer, a signed installer whose embedded official installer is not the
  reviewed one, another architecture or edition, a version not served, a
  truncated download, an unreachable source, a 404, a line that is not the
  panel's, a smuggled shell command); a held lock, a stale lock, a run
  interrupted mid-change, an interrupted rotation; a release whose service
  fails to start (rolled back); IPv6 only (GitHub unreachable, the relay over
  `[::1]`); collection as `monitor-agent` under every directive of the unit.
  The same on Debian 13 (systemd, 96 MB of memory), under OpenRC in Alpine,
  and, time-boxed, in an unprivileged LXC container.
- The same job also tests: the installed agent refusing, before any
  downloaded file runs, a release signed by a key an older bootstrap still
  holds and an older signed release (an installer that would leave a marker
  never runs); manifests with a duplicated or an extra file entry; and,
  through a pseudo-terminal with the saved snippet pasted into an
  interactive root shell, a multi-line paste, input arriving during the
  install, a pasted `yes` after the line, Ctrl-C and SIGTERM during a hanging
  download -- nothing reaching the shell, no temporary directory or token
  left, the terminal's settings restored exactly.
- The bootstrap's `KEYS` must equal `release.keys`, and the embedded official
  installer its recorded SHA-256; custom-ci checks both and reports when the
  hub's `install.sh` has moved on.
- The hub's `custom-ci` runs `scripts/custom-exposure-e2e.sh` against this
  edition built from the branch of the same name, and
  `scripts/custom-lifecycle-e2e.sh`: the same lifecycle against a real hub,
  with the panel's own commands and the hub's own `install.sh`.
