# Production key ceremony and release guide (custom Linux edition)

For the owner. Everything here runs on **your own computer**. Never on the
development VPS, a hub, a node, in GitHub Actions, or in a conversation. The
only things that ever leave your computer are **public keys, fingerprints and
signatures**. Background and the trust model: `custom/LINUX.md`.

Every command below was dry-run with throwaway keys (OpenSSL 3.0.13): key
generation with a passphrase, public-key export, fingerprints, signing with the
encrypted key, and a production-edition binary built with those keys
verifying a release they signed.

---

## 1. What you need

| | Requirement |
|---|---|
| Computer | Your own laptop or desktop with full-disk encryption, screen lock and up-to-date OS. Ideally disconnect the network while generating keys and while signing. Not a VPS, not a shared machine. |
| OpenSSL | **3.0 or later** (`openssl version`). Ed25519 signing of raw files (`pkeyutl -rawin`) does not exist in 1.1.1 or in macOS's built-in LibreSSL. Linux: the distribution's `openssl` (Ubuntu 22.04+, Debian 12+, Fedora). macOS: `brew install openssl@3`, then use `$(brew --prefix openssl@3)/bin/openssl`. Windows: WSL (Ubuntu) recommended, or Git for Windows' OpenSSL 3. |
| Hashing | `sha256sum` (Linux, WSL) or `shasum -a 256` (macOS); `od`, `tail`, `base64` (standard). |
| Storage | Two removable media (USB sticks or SD cards) for backups, kept in two different places; a password manager; paper. |
| For releases (online steps only) | GitHub CLI `gh`, logged in as you: to download build artifacts, verify attestations and start the publish workflow. |

On macOS, replace `sha256sum` with `shasum -a 256` and `base64 -w0` with
`base64` everywhere below.

---

## 2. Generate the two keys (once)

```sh
umask 077
mkdir -p ~/monitor-release-keys && cd ~/monitor-release-keys
openssl version                       # must say 3.x
# Each asks for a passphrase twice: a long one, different for each key.
openssl genpkey -algorithm ed25519 -aes256 -out release-current.key
openssl genpkey -algorithm ed25519 -aes256 -out release-next.key
head -1 release-current.key release-next.key   # both: -----BEGIN ENCRYPTED PRIVATE KEY-----
```

`current` signs releases. `next` is generated now so every released agent
already trusts it. It is used only for a rotation or if `current` is
compromised.

### Test each key once

Proves the passphrase works before anything depends on it:

```sh
for k in current next; do
  openssl pkey -in release-$k.key -pubout -out release-$k.pub.pem      # asks the passphrase
  printf 'ceremony test\n' > t
  openssl pkeyutl -sign -inkey release-$k.key -rawin -in t -out t.sig  # asks the passphrase
  openssl pkeyutl -verify -pubin -inkey release-$k.pub.pem -rawin -in t -sigfile t.sig
done                                                                   # "Signature Verified Successfully" twice
rm -f t t.sig
```

---

## 3. Record the public keys and fingerprints (your independent record)

```sh
for k in current next; do
  RAW=$(openssl pkey -pubin -in release-$k.pub.pem -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')
  FP=$(openssl pkey -pubin -in release-$k.pub.pem -outform DER | tail -c 32 | sha256sum | cut -d' ' -f1)
  echo "$k  key-id ${FP%"${FP#????????????????}"}  fingerprint $FP  raw $RAW"
done | tee fingerprints.txt
```

- **Fingerprint** = SHA-256 of the 32-byte raw public key, 64 hex digits.
  **Key id** = its first 16 digits; manifests name the key by it.
- Keep `fingerprints.txt` and both `release-*.pub.pem` files with your
  backups, **write both fingerprints on paper**, and store a copy in your
  password manager. This record is the trust anchor for every first install:
  a node trusts a key only after you have compared it with this record.
  Never compare against a key or fingerprint that came with a download.

### 3.1 The Linux 增强版 bootstrap (once per key set)

The bootstrap (`scripts/custom-linux/bootstrap.sh`, `custom/LINUX.md` →
"Linux 增强版引导脚本") is how this record reaches a VPS without a hub in
between: it carries both public keys and their fingerprints, and you keep it
yourself (a Termius snippet, your notes). When you save it:

1. take it from this repository at a release tag, and read it;
2. compare both fingerprints in its `KEYS` block with this record;
3. note its SHA-256 here, beside the fingerprints (custom-ci prints the
   value for every commit, and release notes name it).

Never take it from the hub or from a page the hub shows. It changes only
with the keys (§7) or when it is itself revised; the first line names its
revision.

---

## 4. Protect and back up the private keys

- `release-current.key` and `release-next.key` are already encrypted with
  their passphrases (AES-256). Keep them that way. Never export an
  unencrypted copy.
- Copy `release-current.key`, `release-next.key`, both `.pub.pem` files and
  `fingerprints.txt` to **two** removable media. Store them in two different
  places. Optionally put them in an encrypted volume first (VeraCrypt, LUKS,
  an encrypted APFS image).
- Store each passphrase in your password manager, with a sealed paper copy
  kept apart from the media.
- Keep `release-next.key` **only** on the backups if you can: it is needed
  rarely. Keep `release-current.key` on your computer only if the disk is
  encrypted and not synced to any cloud folder (iCloud, OneDrive, Dropbox,
  Google Drive).
- Once a year, check that both backups still open and that each passphrase
  still decrypts its key (the test in §2).
- Never send, upload, paste or photograph a `.key` file or a passphrase.

---

## 5. What to give me (public only)

Send exactly these, for example pasted into the conversation:

1. `release-current.pub.pem` and `release-next.pub.pem` (each 3 lines,
   beginning `-----BEGIN PUBLIC KEY-----`).
2. The two lines of `fingerprints.txt`.

I will then, on a branch of the agent repository:
- add both raw keys to `custom/keys/release.keys` (`<raw hex> current|next <date>`);
- add each public key as `custom/keys/<key id>.pem`;
- check that the files you sent, the raw keys and the fingerprints agree;
- push for CI. A production build then reports both key ids and fingerprints
  (`monitor-agent release-keys`).

**Check that commit yourself** against your paper record: the two hex lines in
`release.keys`, and the fingerprints CI prints. Nothing is released until you
have done so.

---

## 6. Signing a release (each custom Linux release)

Signing happens in two places on your computer:
- **online**: download, verify, start the publish workflow;
- **key**: network off, encrypted key available.

Only the two small manifest files go from the online side to the key side.
Only the two signatures come back.

### 6.1 Online: get the build and verify it before signing

The build run is `custom-linux-build`; its run id is in the Actions page and
the run's summary.

```sh
RUN=<custom-linux-build run id>; V=<version, e.g. 1.3.0.1>; C=<the commit you approved>
mkdir -p ~/monitor-release-$V && cd ~/monitor-release-$V
gh run download "$RUN" -R AlanWalkBill123/agent -n custom-linux-release -D .
sha256sum -c sha256sums.txt
gh run view "$RUN" -R AlanWalkBill123/agent --json headBranch,headSha,conclusion,path   # custom, $C, success, custom-linux-build.yml
for f in monitor-agent-custom-x86_64-unknown-linux-musl monitor-agent-custom-aarch64-unknown-linux-musl \
         install-custom.sh monitor-agent-custom-x86_64.manifest monitor-agent-custom-aarch64.manifest; do
  gh attestation verify "$f" -R AlanWalkBill123/agent \
    --signer-workflow AlanWalkBill123/agent/.github/workflows/custom-linux-build.yml \
    --source-ref refs/heads/custom --source-digest "$C"
done
for a in x86_64 aarch64; do
  M=monitor-agent-custom-$a.manifest
  cat "$M"                                          # read it
  sed -n 's/^file //p' "$M" | while read -r f size sha; do echo "$sha  $f"; done | sha256sum -c -
done
```

Sign only if every check passed and each manifest shows:
- `name monitor-agent-custom`
- `edition custom-linux` (never `custom-linux-test`)
- `version $V`
- the right `arch`
- `commit $C`
- `key` = your **current** key id (or `next` during a rotation)

### 6.2 Key side: sign

Copy the two `.manifest` files to the signing session (the same computer with
the network off, or a separate offline machine), then:

```sh
cd ~/monitor-release-keys
for a in x86_64 aarch64; do
  M=/path/to/monitor-agent-custom-$a.manifest
  openssl pkeyutl -sign -inkey release-current.key -rawin -in "$M" -out "$M.sig"       # asks the passphrase
  openssl pkeyutl -verify -pubin -inkey release-current.pub.pem -rawin -in "$M" -sigfile "$M.sig"
  echo "$a: $(base64 -w0 "$M.sig")"
done
```

Each signature is 64 bytes, 88 characters in base64. Bring only these two
lines back.

### 6.3 Online: publish

```sh
gh workflow run custom-linux-publish.yml -R AlanWalkBill123/agent --ref custom \
  -f run_id="$RUN" -f confirm="custom-linux-v$V" \
  -f sig_x86_64='<88 characters>' -f sig_aarch64='<88 characters>'
```

The `verify` job re-checks everything:
- the run, the hashes and the provenance;
- your signatures, with the key listed at the build commit;
- the release's own binary accepting the release.

`publish` then waits for your approval in the `release` environment and
publishes exactly those files. Approve only after reading the summary.

### 6.4 Rules

- Sign **one** build per version, and only the build you verified.
- **Retrying publication is allowed** when the files are identical: the same
  build run id, its unchanged artifact (the publish workflow re-checks every
  hash and the provenance), and the same two signatures. A publish run that
  failed for a reason outside the signed files (a workflow bug, a GitHub
  outage, an approval left to expire) can be run again this way, after the
  workflow is fixed if it was at fault. The signatures stay valid because
  they cover the manifests, and the manifests cover the exact bytes.
- **Rebuilding or signing different artifacts under the same version is
  forbidden.** If the signed files themselves are lost or wrong (artifact
  expired, a wrong file noticed, a build you did not verify): **discard the
  signatures**, bump the version (`LINUX_REVISION` + 1), and start a new
  build. Never sign a second build under a version you already signed. Never
  rebuild, edit or re-upload an artifact after signing.
- The signature covers the manifest. The manifest covers the exact binary
  and installer bytes. A different byte anywhere fails every check.

---

## 7. Rotation, revocation and compromise

| Situation | What to do |
|---|---|
| **Planned rotation** (e.g. yearly) | Generate a new key (`release-next2.key`, §2–4). On a branch: in `release.keys`, make the old `next` key `current`, add the new key as `next`, remove the old `current`. Build that release with `key: next` (the old next, which every node trusts) and sign it with that key. Nodes upgrading to it accept it; from then on releases are signed with it. Send me the new public key and fingerprint as in §5. |
| **`current` key lost** (backups unusable) | As a rotation, but there is no old current key to retire. Sign the next release with `next`. |
| **`current` key possibly compromised** | 1. Generate a replacement next key. 2. Release N+1 signed with `next`, with the compromised key removed from `release.keys`. 3. Publish an advisory naming the compromised key id: "install only custom-linux-v…N+1 or later; check that the installer prints key `<next id>`". Nodes are still on releases that trust the old key, but nothing installs without a root operator running the installer. Upgrade every node to N+1, verifying with the installed agent as usual. |
| **Both keys compromised or lost** | Generate a fresh pair (§2–4) and release with it. Nodes cannot verify it: on each node, do a **first switch** again (`custom/LINUX.md`) with the new public key and the fingerprint from your new paper record. The old releases stay installable only as downgrades of nodes still trusting the old keys. Announce the old key ids as revoked. |
| **A bad release** (not a key problem) | Publish a higher version; nodes refuse to go back without `--allow-downgrade`. Do not delete the old release silently: name it in the notes. |
| **After any change to `release.keys`** | The bootstrap's `KEYS` block changes with it (custom-ci refuses one that differs). Save the new bootstrap as in §3.1 and replace the old snippet (`custom/LINUX.md`, "Updating the bootstrap"). After a planned rotation the old snippet keeps working until a release is signed with the new key. **After a suspected compromise, replace it and delete every copy of the old one at once**: it still trusts the compromised key and would install files signed with it on a fresh VPS. |
| **GitHub account compromised** | Your private keys are not there, so nothing can be signed. The attacker can add a key to `release.keys` and build, but nodes running a release you signed refuse anything not signed by your keys. First installs refuse any key whose fingerprint differs from your paper record. Rotate the GitHub credentials, then review `custom/keys/` and the workflow files before the next release. |

---

## 8. Release order (Windows agent, custom Linux agent, hub)

Each step stops for your approval. Nothing is deployed by CI.

0. **Keys.** You complete §2–5. I add the public keys on the agent branch,
   CI passes, and you check the commit against your record.
1. **Final agent verification and merge.** custom-ci passes on the exact head
   of `feat/exposure-custom-linux`. Then the release notes are finalised:
   - `custom/notes/custom-v1.3.0.2.md`;
   - `custom/notes/custom-linux-v1.3.0.1.md`, with your key id and fingerprint.

   Then merge into `custom`.
2. **Windows agent 1.3.0.2.** Actions → `custom-release` on `custom`, release
   `2`, confirm `custom-v1.3.0.2`. It reruns the full CI and attests, then
   waits for your approval. Afterwards verify the release, its SHA-256 and its
   attestation.
3. **Custom Linux agent 1.3.0.1.**
   1. `custom-linux-build`, release `1`, confirm `custom-linux-v1.3.0.1`, key
      `current`. It reruns the full CI on that commit.
   2. Sign offline (§6).
   3. `custom-linux-publish`, then approve.
   4. Verify the published release with your own record (the first-switch
      checks in `custom/LINUX.md`, on your computer).
4. **Hub custom-v1.6.0.8.** On a hub branch:
   1. Pin `windows-agent.pin` to `1.3.0.2 custom-v1.3.0.2 <sha256>`.
   2. Fill `custom-linux-agent.pin` with the two published manifests' SHA-256.
   3. Finalise `custom/notes/custom-v1.6.0.8.md`.
   4. Run custom-ci, `custom-build`, and `custom-windows-e2e` (pinned release,
      no agent branch) on that exact commit.

   Then merge the hub feature branch and the pin commit into `custom`. The
   push reruns custom-ci, custom-build and custom-windows-e2e on the final
   commit. Then Actions → `custom-release`, release `8`, confirm
   `custom-v1.6.0.8`, and approve. Then verify the release, the image digest,
   anonymous pulls for amd64 and arm64, and the bundled Windows agent.
5. **Deploy hub custom.8** (you; drop-in, see `custom/DEPLOYMENT.md`).
   Exposure stays off everywhere, and inspection and notification settings
   are unchanged.
6. **Acceptance** on the small VPS and the Windows VPS (§9).
7. Only then: important production nodes, one at a time.

---

## 9. Acceptance tests (before important nodes)

Keep exposure notices **off** during these tests (暴露面监控 → 通知设置): no
test message goes to your production channels.

### 9.1 Small Linux VPS (256–512 MB; an LXC container works the same way)

As root on the VPS, which runs the official agent installed by your hub:

```sh
# before
free -m; systemctl show monitor-agent -p MemoryCurrent
grep VmHWM /proc/$(pidof monitor-agent)/status
sha256sum /etc/systemd/system/monitor-agent.service > /root/unit.before
```

1. **Switch** with the first-switch block in `custom/LINUX.md`, using the key
   file and fingerprint from **your** record. Expected: `monitor-agent
   1.3.0.1 (custom-linux) installed`.
2. **Check identity and sandbox.** All must hold:
   - `/opt/monitor/monitor-agent version` shows `custom-linux` and your key ids;
   - `release-keys` shows both fingerprints exactly as on paper;
   - `sha256sum -c /root/unit.before` → OK (unit unchanged);
   - `ps -o user= -C monitor-agent` → `monitor-agent`;
   - the panel shows the node online, with normal metrics;
   - 暴露面监控 shows 未开启.
3. **Enable collection.** Run
   `sh /opt/monitor/custom/current/install-custom.sh --exposure on`. Within
   about a minute the node reads 正常, 范围 shows a `net:[…]` id, and 自检 shows 通过.
   Compare the endpoints with `ss -tulnH` (as root). Every listener there
   appears on the page, except UDP client sockets, which may come and go.
   On LXC the page shows the container's own namespace.
4. **After one hour,** repeat the "before" commands. Pass criteria:
   - agent memory up by less than 1 MB;
   - `MemoryCurrent` well under the 64 MB cap;
   - `journalctl -u monitor-agent --since -1h` shows no repeated errors;
   - 正常 with a collection time under 15 minutes old.
5. **Change detection (optional).** Run `python3 -m http.server 18080 &`.
   After about 15 minutes the port shows 待确认 (1/2). After about 30 minutes
   it shows 新监听 in the history. Stop the server: after two more collections
   it is recorded as 消失. Nothing is sent, because notices are off.
6. **Review the baseline:** remove anything unexpected, then 标记已审核.
7. **Rollback drill.** `--exposure off` (node reads 未开启, endpoints kept).
   Optionally return to the official agent with your hub's
   `install.sh --upgrade` and check the version and the panel, then switch
   back with step 1.

### 9.2 Windows VPS (after hub custom.8 is deployed)

In an elevated PowerShell on the VPS:

```powershell
$exe = "$env:ProgramFiles\Monitor Agent\monitor-agent.exe"
& $exe status; Get-Process monitor-agent | Select-Object WS, PM   # before
```

1. **Upgrade** with the panel's Windows upgrade command (Windows page). Then
   `& $exe version` shows `1.3.0.2`, `status` shows `exposure collection: off`
   and LocalService, and the panel shows the node online and 未开启.
2. **Check privileges.** `sc.exe qprivs monitor-agent` lists only
   `SeChangeNotifyPrivilege`; `sc.exe qc monitor-agent` shows
   `NT AUTHORITY\LocalService`.
3. **Enable collection.** Run `& $exe install --exposure on`. The page reads
   正常 within a minute. Compare with
   `Get-NetTCPConnection -State Listen | Select-Object -Unique LocalAddress, LocalPort`
   and `Get-NetUDPEndpoint`.
4. **After one hour,** check `Get-Process monitor-agent` (working set up by
   less than 2 MB) and the end of `C:\ProgramData\monitor-agent\logs\agent.log`
   (no repeated errors).
5. **Rollback drill.**
   1. `& $exe install --exposure off` (未开启, view kept).
   2. Download `monitor-agent-x86_64-pc-windows-msvc.exe` from the GitHub
      release `custom-v1.3.0.1`.
   3. Check `(Get-FileHash <file>).Hash` against
      `d39a6b371af565923c7fef5962c1936449f2151a2690df28472d072c4e6c13a8`.
   4. Run `<file> install`. Expected: version 1.3.0.1 with the configuration
      kept.
   5. Upgrade again with the panel's command.

Record the results of 9.1 and 9.2 (versions, fingerprints seen, memory
before and after, endpoint counts). They are the acceptance evidence for
production.
