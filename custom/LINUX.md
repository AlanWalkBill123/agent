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
| Installed by | `curl <hub>/install.sh \| sh` | `install-custom.sh` from a verified release |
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
- **Off by default.** Only root on the node switches it on. The hub can
  neither switch it on nor change what is collected; the agent sends nothing
  to a hub that does not announce `capabilities.exposure`.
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
  install one. The custom path never runs `curl <hub> | sh`.

### First switch from the official agent (independent bootstrap)

Nothing on the node can verify yet, so trust comes from **your own record of
the key**, made at the key ceremony (`custom/KEY-CEREMONY.md`): the public key
file you kept and its full fingerprint. A key file downloaded next to the
artifacts, or from this repository, is never trusted by itself: whoever could
replace the artifacts could replace it too. Nothing downloaded is executed
until the key matches your record and both files match the signed manifest.

```sh
# as root, in an empty root-owned directory
umask 077; cd "$(mktemp -d)"
V=1.3.0.1; ARCH=$(uname -m)   # x86_64 or aarch64
B=https://github.com/AlanWalkBill123/agent/releases/download/custom-linux-v$V
M=monitor-agent-custom-$ARCH.manifest
for f in monitor-agent-custom-$ARCH-unknown-linux-musl $M $M.sig install-custom.sh; do curl -fsSLO "$B/$f"; done
# release.pem: the public key file from YOUR ceremony record (copy it over);
# FP: its fingerprint as YOU wrote it down. Not from the download.
FP=<64 hex digits from your record>
[ "$(openssl pkey -pubin -in release.pem -outform DER | tail -c 32 | sha256sum | cut -d' ' -f1)" = "$FP" ] && echo "key matches the record"
openssl pkeyutl -verify -pubin -inkey release.pem -rawin -in $M -sigfile $M.sig     # "Signature Verified Successfully"
sed -n 's/^file //p' $M | while read -r f size sha; do echo "$sha  $f"; done | sha256sum -c -   # both files OK
sed -n 's/^\(name\|edition\|version\|arch\) //p' $M                                  # monitor-agent-custom, custom-linux, $V, $ARCH
# only now is the installer trusted; it checks all of this again itself:
sh ./install-custom.sh --first-install --trust-key release.pem --fingerprint "$FP" [--exposure on]
```

The installer copies the four files into a private directory, refuses a key
whose fingerprint is not the one given, verifies the signature with
`openssl pkeyutl -verify -rawin` (OpenSSL 3), checks the key id, name,
edition, architecture and both files' sizes and hashes, has the new binary
verify its own release, and only then stops the service and swaps the binary.
The unit, the env file and the user are left as they are; the unit must still
carry `User=monitor-agent`, `NoNewPrivileges=yes`, `ProtectSystem=strict`,
`ProtectHome=yes` and `PrivateDevices=yes`, or the installer refuses. A binary
that does not start is replaced by the previous one and the service restarted.
After the switch, `monitor-agent release-keys` prints the fingerprints the
installed edition trusts: compare them with your record once.

Without OpenSSL 3 on the node: run the same checks on your own computer
(the block above up to the installer, with `shasum -a 256` on macOS), note
`sha256sum $M`, copy the four files over, and run
`install-custom.sh --first-install --manifest-sha256 <hex>`; the node then
checks that it holds exactly that manifest and every file against it.

Optional provenance check on any machine with `gh`:
`gh attestation verify <file> --repo AlanWalkBill123/agent --signer-workflow AlanWalkBill123/agent/.github/workflows/custom-linux-build.yml`.

### Upgrade

```sh
umask 077; cd "$(mktemp -d)"     # the four files of the new release, from GitHub or the hub relay
/opt/monitor/monitor-agent verify-release ./monitor-agent-custom-$ARCH.manifest && sh ./install-custom.sh
```

The installed agent verifies the new release (including the installer about
to run) with the keys compiled into it, before anything executes. The
installer verifies again from its private copy.

### Rollback

`install-custom.sh` keeps the current and the previous release under
`/opt/monitor/custom/{current,previous}` (root-only).

```sh
sudo sh /opt/monitor/custom/current/install-custom.sh --rollback   # previous custom release, re-verified
sudo sh ./install-custom.sh --allow-downgrade                      # any older signed release, explicitly
curl -fsSL https://<hub>/install.sh | sudo sh -s -- --upgrade     # back to the official agent
```

A downgrade is refused unless `--rollback` or `--allow-downgrade` is given;
either way the signature and every file are verified.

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
- **Revoking a release** (a bad build): publish a higher version; nodes
  never accept a lower one without `--allow-downgrade`. A GitHub release can be
  deleted, but nodes that saved its files can still install them as a
  downgrade, so the advisory names the version.

## Tests

- Unit tests (`cargo test --features custom-linux`, and `--features test-keys`):
  manifest parsing, every refusal, downgrade rules, the key file, the
  collector against fixtures and the real tables, the 64 KiB bound.
- `custom-ci` job `custom-linux` (amd64 and arm64 runners, as root): the
  official agent installed by the hub's `install.sh`, then
  `scripts/custom-linux/test-edition.sh`: first switch, upgrade, rollback,
  authorised downgrade, every refusal (untrusted key, forged key id, altered
  binary or installer, another architecture, the other edition, a wrong
  manifest hash, a downgrade), exposure on and off, collection as
  `monitor-agent` under every directive of the unit, `ProcSubset=pid` read as
  unsupported, and the switch back to the official agent. The same under
  OpenRC in an Alpine container.
- The hub's `custom-ci` runs `scripts/custom-exposure-e2e.sh` against this
  edition built from the branch of the same name.
