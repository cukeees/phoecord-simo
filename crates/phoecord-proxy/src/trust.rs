//! Add the local CA to the certificate stores Discord reads (and remove it again).

use crate::ca::CA_NAME;
use anyhow::{Context, Result, bail};
use std::path::Path;
#[cfg(all(unix, not(target_os = "macos")))]
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// How long `certutil` may wait for the user to answer Windows's "install this certificate?"
/// window (or to show it at all). A launch with no console has nobody to see a window hidden
/// behind others: after this it fails with a message instead of hanging for good.
pub const PROMPT_LIMIT: Duration = Duration::from_secs(120);
/// How long a plain store lookup may take.
pub const LOOKUP_LIMIT: Duration = Duration::from_secs(30);

/// `cmd.output()` that ends the child after `limit` and says so, instead of waiting for it
/// forever.
pub fn output_within(cmd: &mut Command, limit: Duration) -> Result<Output> {
    use std::io::Read;
    let what = format!("{cmd:?}");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("running {what}"))?;
    fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = r.read_to_end(&mut v);
            v
        })
    }
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let started = Instant::now();
    let status = loop {
        if let Some(s) = child
            .try_wait()
            .with_context(|| format!("waiting for {what}"))?
        {
            break s;
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "{what} did not finish in {} s and was stopped",
                limit.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let join = |h: Option<std::thread::JoinHandle<Vec<u8>>>| {
        h.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    Ok(Output {
        status,
        stdout: join(out),
        stderr: join(err),
    })
}

/// The SHA-256 of a DER certificate as lower-case hex: what the install log stores.
pub fn sha256_hex(der: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, der).as_ref())
}

/// The SHA-1 thumbprint as lower-case hex (what Windows and the macOS keychain list).
pub fn sha1_hex(der: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, der).as_ref())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The DER of the certificate in `ca_pem`.
fn read_der(ca_pem: &Path) -> Result<Vec<u8>> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let pem = std::fs::read(ca_pem).with_context(|| format!("reading {}", ca_pem.display()))?;
    Ok(CertificateDer::from_pem_slice(&pem)
        .context("not a PEM certificate")?
        .to_vec())
}

/// The SHA-256 fingerprint (lower-case hex) of the certificate in `ca_pem`.
pub fn fingerprint(ca_pem: &Path) -> Result<String> {
    Ok(sha256_hex(&read_der(ca_pem)?))
}

/// The SHA-1 thumbprint (lower-case hex) of the certificate in `ca_pem`: what Windows lists and
/// what [`uninstall_thumbprint`] removes by.
pub fn thumbprint(ca_pem: &Path) -> Result<String> {
    Ok(sha1_hex(&read_der(ca_pem)?))
}

/// Remove exactly the certificate with this SHA-1 thumbprint from Current User > Trusted Root, and
/// nothing else (no name match): portable mode takes back only the certificate it added.
#[cfg(windows)]
pub fn uninstall_thumbprint(sha1: &str) -> Result<()> {
    run(crate::process::command("certutil").args(["-user", "-delstore", "Root", sha1]))
}

/// Only Windows has a portable mode, so there is no per-session trust to take back elsewhere.
#[cfg(not(windows))]
pub fn uninstall_thumbprint(_sha1: &str) -> Result<()> {
    bail!("removing a certificate by thumbprint is only implemented on Windows")
}

/// Does the `security find-certificate -a -Z` listing hold a certificate with this SHA-1 or SHA-256?
pub fn macos_listing_has(listing: &str, sha1: &str, sha256: &str) -> bool {
    listing.lines().any(|l| {
        let l = l.trim();
        l.strip_prefix("SHA-1 hash:")
            .or_else(|| l.strip_prefix("SHA-256 hash:"))
            .map(|h| h.trim().to_lowercase())
            .is_some_and(|h| h == sha1 || h == sha256)
    })
}

/// Does the PEM that `certutil -L -a` printed hold exactly the certificate with this SHA-256?
pub fn pem_text_matches(pem: &str, sha256: &str) -> bool {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    CertificateDer::from_pem_slice(pem.as_bytes()).is_ok_and(|d| sha256_hex(&d) == sha256)
}

/// Is the certificate in `ca_pem` (this exact one, not just one with the same name) in the stores
/// `install` fills? Windows: Current User > Trusted Root, by SHA-1 thumbprint; macOS: the keychains,
/// by hash, and trusted there (`security verify-cert`); Linux: every NSS database that exists must
/// hold it.
pub fn is_trusted(ca_pem: &Path) -> Result<bool> {
    let der = read_der(ca_pem)?;
    let (sha1, sha256) = (sha1_hex(&der), sha256_hex(&der));
    #[cfg(windows)]
    {
        // `-store` only looks the thumbprint up (no chain or revocation check, so it works offline).
        let _ = &sha256;
        let out = output_within(
            crate::process::command("certutil").args(["-user", "-store", "Root", &sha1]),
            LOOKUP_LIMIT,
        )?;
        Ok(out.status.success())
    }
    #[cfg(target_os = "macos")]
    {
        let out = crate::process::command("security")
            .args(["find-certificate", "-a", "-Z", "-c", CA_NAME])
            .output()
            .context("running security")?;
        if !(out.status.success()
            && macos_listing_has(&String::from_utf8_lossy(&out.stdout), &sha1, &sha256))
        {
            return Ok(false);
        }
        // In the keychain is not trusted: `add-trusted-cert` adds the certificate even when its
        // trust setting is refused (no password asked, or the dialog cancelled), and then every
        // connection through the proxy fails. Only the system's own verdict says it is trusted.
        // `-L`: local only, nothing is fetched.
        let out = crate::process::command("security")
            .args(["verify-cert", "-L", "-q", "-c"])
            .arg(ca_pem)
            .output()
            .context("running security")?;
        Ok(out.status.success())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = &sha1;
        let dbs: Vec<_> = nss_dbs()
            .into_iter()
            .filter(|d| d.join("cert9.db").exists())
            .collect();
        if dbs.is_empty() {
            return Ok(false);
        }
        for db in dbs {
            let out = crate::process::command("certutil")
                .arg("-d")
                .arg(format!("sql:{}", db.display()))
                .args(["-L", "-a", "-n", CA_NAME])
                .output()
                .context("running certutil")?;
            if !out.status.success()
                || !pem_text_matches(&String::from_utf8_lossy(&out.stdout), &sha256)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn run(cmd: &mut Command) -> Result<()> {
    let what = format!("{cmd:?}");
    let out = output_within(cmd, PROMPT_LIMIT)?;
    if !out.status.success() {
        bail!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// NSS databases Chromium/Electron builds of Discord read on Linux (native, Flatpak, Snap).
#[cfg(all(unix, not(target_os = "macos")))]
fn nss_dbs() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let data = dirs::data_dir().unwrap_or_else(|| home.join(".local/share"));
    nss_dbs_in(&home, &data)
}

/// [`nss_dbs`] for a home folder and its `$XDG_DATA_HOME`: those that exist, and one to make where
/// there is none. Chromium takes `~/.pki/nssdb` when that folder exists and `pki/nssdb` of the data
/// folder when it does not, so making the first beside the second would hide the certificates the
/// user has there. A Flatpak sees no `.pki` of its own unless its manifest keeps one: its data
/// folder always counts.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn nss_dbs_in(home: &Path, data: &Path) -> Vec<std::path::PathBuf> {
    let either = |home: &Path, data: &Path| {
        let (old, new) = (home.join(".pki/nssdb"), data.join("pki/nssdb"));
        match (old.is_dir(), new.is_dir()) {
            (true, true) => vec![old, new],
            (false, true) => vec![new],
            _ => vec![old],
        }
    };
    let mut v = either(home, data);
    for app in [
        "com.discordapp.Discord",
        "com.discordapp.DiscordCanary",
        "dev.vencord.Vesktop",
    ] {
        let base = home.join(".var/app").join(app);
        if base.exists() {
            v.push(base.join("data/pki/nssdb"));
            v.extend(Some(base.join(".pki/nssdb")).filter(|old| old.is_dir()));
        }
    }
    let snap = home.join("snap/discord/current");
    if snap.exists() {
        v.extend(either(&snap, &snap.join(".local/share")));
    }
    v
}

/// The certificates a Phoenix started by `phoecord launch` trusts on Linux, in the data folder.
pub const BUNDLE_FILE: &str = "ca-bundle.pem";

/// Where distributions keep their root certificates in one PEM file, as `rustls-native-certs` and
/// OpenSSL look for them: Debian, Ubuntu, Arch, Gentoo; Fedora; openSUSE; Alpine and others.
pub const SYSTEM_BUNDLES: [&str; 6] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/var/lib/ca-certificates/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

/// Writes [`BUNDLE_FILE`] into `data`: the root certificates this computer trusts and PhoeCord's
/// CA from `ca_pem`. Phoenix on Linux checks servers against the system's bundle, not the NSS
/// databases [`install`] fills, and only root may change that one; it reads the file
/// `SSL_CERT_FILE` names in its place, so `phoecord launch` hands it this file.
///
/// `current` is `SSL_CERT_FILE` as the launch found it: the user's own file is the base then. When
/// it is this very file (a restart from inside the client) it is kept, with the base it was made
/// from. `system` is [`SYSTEM_BUNDLES`]; the first one that holds a certificate counts.
pub fn client_bundle(
    ca_pem: &Path,
    data: &Path,
    current: Option<&Path>,
    system: &[&Path],
) -> Result<std::path::PathBuf> {
    let ca = std::fs::read(ca_pem).with_context(|| format!("reading {}", ca_pem.display()))?;
    let ca = ca.trim_ascii();
    let out = data.join(BUNDLE_FILE);
    let holds = |text: &[u8], what: &[u8]| text.windows(what.len()).any(|w| w == what);
    let own = std::fs::read(&out).unwrap_or_default();
    if current == Some(out.as_path()) && holds(&own, ca) {
        return Ok(out);
    }
    let base = current
        .filter(|c| *c != out)
        .into_iter()
        .chain(system.iter().copied())
        .filter_map(|p| std::fs::read(p).ok())
        .find(|text| holds(text, b"-----BEGIN CERTIFICATE-----"))
        .context("no file with the system's root certificates was found")?;
    let mut text = base.trim_ascii_end().to_vec();
    text.push(b'\n');
    text.extend_from_slice(ca);
    text.push(b'\n');
    if text != own {
        phoecord_core::atomic::write(&out, &text)
            .with_context(|| format!("writing {}", out.display()))?;
    }
    Ok(out)
}

pub fn install(ca: &Path) -> Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if crate::process::command("certutil")
            .arg("-H")
            .output()
            .is_err()
        {
            bail!(
                "`certutil` is missing: install NSS tools (Arch: nss, Debian/Ubuntu: libnss3-tools, Fedora: nss-tools)"
            );
        }
        for db in nss_dbs() {
            if !db.join("cert9.db").exists() {
                std::fs::create_dir_all(&db)?;
                run(crate::process::command("certutil")
                    .arg("-d")
                    .arg(format!("sql:{}", db.display()))
                    .args(["-N", "--empty-password"]))?;
            }
            run(crate::process::command("certutil")
                .arg("-d")
                .arg(format!("sql:{}", db.display()))
                .args(["-A", "-t", "C,,", "-n", CA_NAME, "-i"])
                .arg(ca))?;
            println!("trusted in {}", db.display());
        }
        println!(
            "\nApps that use the system store instead (possibly Discord's native client) need it there too;\n\
             that takes root, so run it yourself:\n  Arch/Fedora:   sudo trust anchor --store {0}\n  \
             Debian/Ubuntu: sudo cp {0} /usr/local/share/ca-certificates/phoecord.crt && sudo update-ca-certificates",
            ca.display()
        );
    }
    #[cfg(windows)]
    {
        // Current-user store: no admin needed; Windows asks you to confirm once.
        run(crate::process::command("certutil")
            .args(["-user", "-addstore", "Root"])
            .arg(ca))?;
        // certutil exits 0 even when the confirmation was declined or could not be shown (no
        // desktop to show it on): only the store itself says whether the CA is in.
        if !is_trusted(ca)? {
            bail!(
                "Windows did not add the CA to Current User > Trusted Root: the confirmation was                  declined or could not be shown. Run `phoecord trust` again from a normal window                  and answer Yes"
            );
        }
        println!("trusted in your Windows certificate store (Current User > Trusted Root)");
    }
    #[cfg(target_os = "macos")]
    {
        let kc = dirs::home_dir()
            .unwrap_or_default()
            .join("Library/Keychains/login.keychain-db");
        run(crate::process::command("security")
            .args(["add-trusted-cert", "-r", "trustRoot", "-k"])
            .arg(kc)
            .arg(ca))?;
        // The trust setting needs the user's password; without it macOS keeps the certificate
        // and drops the setting, and `security` may still exit 0.
        if !is_trusted(ca)? {
            bail!(
                "macOS added the CA to your login keychain but did not trust it: the password \
                 prompt was cancelled or could not be shown. Run `phoecord trust` again from \
                 Terminal and enter your Mac password, or in Keychain Access open \"{CA_NAME}\", \
                 Trust, When using this certificate: Always Trust"
            );
        }
        println!("trusted in your login keychain");
    }
    Ok(())
}

pub fn uninstall() -> Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    for db in nss_dbs() {
        if db.join("cert9.db").exists() {
            let _ = run(crate::process::command("certutil")
                .arg("-d")
                .arg(format!("sql:{}", db.display()))
                .args(["-D", "-n", CA_NAME]));
            println!("removed from {}", db.display());
        }
    }
    #[cfg(windows)]
    run(crate::process::command("certutil").args(["-user", "-delstore", "Root", CA_NAME]))?;
    #[cfg(target_os = "macos")]
    run(crate::process::command("security").args(["delete-certificate", "-c", CA_NAME]))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slow() -> Command {
        #[cfg(windows)]
        {
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        }
    }

    #[test]
    fn a_command_that_never_answers_is_stopped_with_a_message() {
        let t = Instant::now();
        let e = output_within(&mut slow(), Duration::from_millis(300)).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(10));
        assert!(format!("{e:#}").contains("did not finish"), "{e:#}");
    }

    #[test]
    fn phoenix_on_linux_gets_the_system_s_roots_and_our_ca() {
        let dir = std::env::temp_dir().join(format!("phoecord-bundle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |n: &str| dir.join(n);
        let pem =
            |n: &str| format!("-----BEGIN CERTIFICATE-----\n{n}\n-----END CERTIFICATE-----\n");
        std::fs::write(at("ca.pem"), pem("ours")).unwrap();
        std::fs::write(at("empty.crt"), "").unwrap();
        std::fs::write(at("roots.crt"), pem("system")).unwrap();
        std::fs::write(at("mine.crt"), pem("user")).unwrap();
        let (gone, empty, roots) = (at("gone.crt"), at("empty.crt"), at("roots.crt"));
        let system = [gone.as_path(), empty.as_path(), roots.as_path()];
        let make = |current: Option<&Path>| {
            let out = client_bundle(&at("ca.pem"), &dir, current, &system).unwrap();
            assert_eq!(out, at(BUNDLE_FILE));
            std::fs::read_to_string(out).unwrap()
        };
        assert_eq!(make(None), pem("system") + &pem("ours"));
        assert_eq!(make(Some(&at("mine.crt"))), pem("user") + &pem("ours"));
        // A restart from inside the client: the file stays as it is, nothing is added twice.
        assert_eq!(make(Some(&at(BUNDLE_FILE))), pem("user") + &pem("ours"));
        // A new CA since: made again from the system's roots.
        std::fs::write(at("ca.pem"), pem("newer")).unwrap();
        assert_eq!(make(Some(&at(BUNDLE_FILE))), pem("system") + &pem("newer"));
        assert!(client_bundle(&at("ca.pem"), &dir, None, &[&gone]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_certificate_goes_where_chromium_looks_on_linux() {
        let home = std::env::temp_dir().join(format!("phoecord-nss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let data = home.join("share");
        let make = |p: &str| std::fs::create_dir_all(home.join(p)).unwrap();
        let dbs = || {
            nss_dbs_in(&home, &data)
                .iter()
                .map(|p| {
                    p.strip_prefix(&home)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(dbs(), [".pki/nssdb"]);
        // A newer Chromium made its own: a new `.pki` would hide it.
        make("share/pki/nssdb");
        assert_eq!(dbs(), ["share/pki/nssdb"]);
        make(".pki/nssdb");
        assert_eq!(dbs(), [".pki/nssdb", "share/pki/nssdb"]);
        // The Flatpak reads its data folder; the one PhoeCord made before is still cleaned up.
        let app = ".var/app/com.discordapp.Discord";
        make(app);
        assert_eq!(dbs()[2..], [format!("{app}/data/pki/nssdb")]);
        make(&format!("{app}/.pki/nssdb"));
        make("snap/discord/current/.local/share/pki/nssdb");
        assert_eq!(
            dbs()[2..],
            [
                format!("{app}/data/pki/nssdb"),
                format!("{app}/.pki/nssdb"),
                "snap/discord/current/.local/share/pki/nssdb".into(),
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn hashes_match_known_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn macos_listing_matches_either_hash_case_insensitively() {
        let l = "keychain: \"x\"\nSHA-256 hash: AABB\nSHA-1 hash: CCDD\n";
        assert!(macos_listing_has(l, "ccdd", "zz"));
        assert!(macos_listing_has(l, "zz", "aabb"));
        assert!(!macos_listing_has(l, "ee", "ff"));
    }

    #[test]
    fn pem_text_must_be_the_same_certificate() {
        let dir = std::env::temp_dir().join(format!("phoecord-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = crate::ca::Authority::load_or_create(&dir).unwrap();
        let pem = std::fs::read_to_string(&ca.ca_pem_path).unwrap();
        let fp = fingerprint(&ca.ca_pem_path).unwrap();
        assert!(pem_text_matches(&pem, &fp));
        assert!(!pem_text_matches(&pem, "00"));
        assert!(!pem_text_matches("garbage", &fp));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
