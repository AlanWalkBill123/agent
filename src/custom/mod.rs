//! Enhanced fork: the custom Linux edition (`--features custom-linux`), the
//! upstream agent plus opt-in exposure collection, distributed under its own
//! name, tags, version and keys. See `custom/LINUX.md`.
//!
//! The edition never replaces itself: it has no download or update code, and
//! the service account cannot write its own binary. What it adds for upgrades
//! is a verifier (`verify-release`) that a root shell runs, through
//! `install-custom.sh`, before installing anything.

pub mod release;

use anyhow::{bail, Result};

/// This edition's own revision on top of the upstream version. Digits and
/// dots only, so the hub's version comparison orders it. Reset to 1 when the
/// upstream version changes (scripts/custom-upstream-sync.sh).
pub const LINUX_REVISION: &str = "1";
pub const AGENT_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".", "1");

/// What the hello announces, and what a manifest must name. A test-key build
/// is a different edition, so neither side can take one for the other.
#[cfg(not(feature = "test-keys"))]
pub const EDITION: &str = "custom-linux";
#[cfg(feature = "test-keys")]
pub const EDITION: &str = "custom-linux-test";

/// The artifact name, never the official `monitor-agent-<arch>-…`.
pub const NAME: &str = "monitor-agent-custom";

pub fn extend_hello(fields: &mut serde_json::Map<String, serde_json::Value>) {
    fields.insert("agent_version".into(), AGENT_VERSION.into());
    fields.insert("edition".into(), EDITION.into());
}

fn usage() {
    println!(
        "monitor-agent {AGENT_VERSION} ({EDITION} edition of upstream agent {})\n\n\
         Run:      monitor-agent --server <url> --token <token> [--interval <secs>] [--iface <list>] [--exposure]\n\
         \x20         --exposure, or MONITOR_EXPOSURE=1, enables exposure collection on this node\n\
         Inspect:  monitor-agent version | release-keys | exposure-check\n\
         Verify:   monitor-agent verify-release <dir>/{NAME}-<arch>.manifest [--allow-downgrade]\n\
         \x20         checks the manifest's signature against this binary's keys, then every file it names",
        env!("CARGO_PKG_VERSION")
    );
}

/// The edition's own commands, or None for the upstream command line.
pub fn command() -> Option<Result<()>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    Some(match args.first().map(String::as_str)? {
        "version" | "--version" | "-V" => {
            println!(
                "monitor-agent {AGENT_VERSION} ({EDITION} build {LINUX_REVISION} of upstream agent {}; {})",
                env!("CARGO_PKG_VERSION"),
                release::key_summary()
            );
            Ok(())
        }
        "release-keys" => {
            // The full fingerprint, to compare with the owner's own record.
            for k in release::keys() {
                println!("{} {} {} {}", k.id, k.role, release::fingerprint(&k.raw), k.origin);
            }
            Ok(())
        }
        "exposure-check" => crate::exposure::check(),
        "verify-release" => verify_command(rest),
        "help" | "-h" | "--help" => {
            usage();
            Ok(())
        }
        _ => return None,
    })
}

fn verify_command(args: &[String]) -> Result<()> {
    let mut manifest = None;
    let mut allow_downgrade = false;
    let mut installed = AGENT_VERSION.to_owned();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--allow-downgrade" => allow_downgrade = true,
            // For install-custom.sh, which compares against the binary in
            // place rather than the one verifying.
            "--installed-version" => installed = it.next().cloned().unwrap_or_default(),
            m if manifest.is_none() && !m.starts_with('-') => manifest = Some(m.to_owned()),
            other => bail!("verify-release: unexpected argument {other}"),
        }
    }
    let Some(manifest) = manifest else { bail!("verify-release: name the manifest file") };
    let policy = release::Policy {
        arch: std::env::consts::ARCH,
        installed: (!installed.is_empty()).then_some(installed.as_str()),
        allow_downgrade,
    };
    let m = release::verify(std::path::Path::new(&manifest), &release::keys(), &policy)?;
    println!("verified {} {} {} signed by {}", m.name, m.version, m.arch, m.key);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reported_version_is_upstreams_plus_this_editions_revision() {
        assert_eq!(AGENT_VERSION, format!("{}.{LINUX_REVISION}", env!("CARGO_PKG_VERSION")));
        assert!(AGENT_VERSION.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
        let mut hello = serde_json::Map::new();
        extend_hello(&mut hello);
        assert_eq!(hello["edition"], EDITION);
        assert_eq!(hello["agent_version"], AGENT_VERSION);
    }
}
