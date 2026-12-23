//! The local certificate authority. Every install makes its own, and it may only sign certificates for
//! Discord's domains (an X.509 name constraint), so trusting it can't expose any other site.

use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose, NameConstraints,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use time::{Duration, OffsetDateTime};

/// The only names the CA can ever sign for (subdomains included).
pub const CONSTRAINED_TO: &[&str] = &["discord.com", "discordapp.com", "discord.gg"];
/// How long a host's certificate is valid.
const LEAF_VALID: Duration = Duration::days(90);
/// A kept certificate with less than this left is made again (a proxy can run for months).
const LEAF_RENEW: Duration = Duration::days(30);
pub const CA_NAME: &str = "PhoeCord local CA (this computer only)";

pub struct Authority {
    issuer: Issuer<'static, KeyPair>,
    pub ca_der: CertificateDer<'static>,
    pub ca_pem_path: PathBuf,
    /// By host, each with the end of its validity.
    leaves: Mutex<HashMap<String, (Arc<CertifiedKey>, OffsetDateTime)>>,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Authority")
    }
}

fn ca_params() -> Result<CertificateParams> {
    let mut p = CertificateParams::new(Vec::<String>::new())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, CA_NAME);
    dn.push(DnType::OrganizationName, "PhoeCord");
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: CONSTRAINED_TO
            .iter()
            .map(|d| GeneralSubtree::DnsName((*d).into()))
            .collect(),
        excluded_subtrees: vec![],
    });
    let now = OffsetDateTime::now_utc();
    p.not_before = now - Duration::days(1);
    p.not_after = now + Duration::days(3650);
    Ok(p)
}

impl Authority {
    /// Load `ca.pem` + `ca.key` from `dir`, creating them on first run and again when `ca.pem` was
    /// cut while it was written ([`is_cut`]). A new CA has to be trusted by the system first.
    pub fn load_or_create(dir: &Path) -> Result<Authority> {
        std::fs::create_dir_all(dir)?;
        let cert_path = dir.join("ca.pem");
        let key_path = dir.join("ca.key");
        let cut = std::fs::read(&cert_path).is_ok_and(|pem| is_cut(&pem));
        if cut {
            tracing::warn!(
                "{} is only half written; making a new CA",
                cert_path.display()
            );
        }
        if cut || !cert_path.exists() || !key_path.exists() {
            let key = KeyPair::generate()?;
            let cert = ca_params()?.self_signed(&key)?;
            // The certificate last: with it missing, the next start makes both again.
            phoecord_core::atomic::write_private(&key_path, key.serialize_pem().as_bytes())?;
            phoecord_core::atomic::write(&cert_path, cert.pem().as_bytes())?;
            tracing::info!("created a new local CA at {}", cert_path.display());
        }
        Authority::load(dir)
    }

    /// Load `ca.pem` + `ca.key` from `dir` without creating anything: an error when either is
    /// missing or unreadable (portable mode uses it to see whether a CA on this PC can be reused).
    pub fn load(dir: &Path) -> Result<Authority> {
        let cert_path = dir.join("ca.pem");
        let key_path = dir.join("ca.key");
        let pem = std::fs::read_to_string(&cert_path)
            .with_context(|| format!("reading {}", cert_path.display()))?;
        let key = KeyPair::from_pem(
            &std::fs::read_to_string(&key_path)
                .with_context(|| format!("reading {}", key_path.display()))?,
        )
        .context("reading ca.key")?;
        let issuer = Issuer::from_ca_cert_pem(&pem, key).context("reading ca.pem")?;
        let ca_der = pem_to_der(&pem)?;
        Ok(Authority {
            issuer,
            ca_der,
            ca_pem_path: cert_path,
            leaves: Mutex::new(HashMap::new()),
        })
    }

    /// A certificate for `host`, made on first use, kept in memory and renewed in time.
    pub fn leaf(&self, host: &str) -> Result<Arc<CertifiedKey>> {
        self.leaf_at(host, OffsetDateTime::now_utc())
    }

    fn leaf_at(&self, host: &str, now: OffsetDateTime) -> Result<Arc<CertifiedKey>> {
        let host = host.to_ascii_lowercase();
        if let Some((kept, until)) = self.leaves.lock().unwrap().get(&host)
            && *until - now > LEAF_RENEW
        {
            return Ok(kept.clone());
        }
        let mut p = CertificateParams::new(vec![host.clone()])?;
        p.distinguished_name.push(DnType::CommonName, host.clone());
        p.is_ca = IsCa::NoCa;
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.use_authority_key_identifier_extension = true;
        let until = now + LEAF_VALID;
        p.not_before = now - Duration::days(1);
        p.not_after = until;
        let key = KeyPair::generate()?;
        let cert = p.signed_by(&key, &self.issuer)?;
        let signer = rustls::crypto::ring::sign::any_supported_type(&PrivateKeyDer::Pkcs8(
            PrivatePkcs8KeyDer::from(key.serialize_der()),
        ))?;
        let ck = Arc::new(CertifiedKey::new(
            vec![cert.der().clone(), self.ca_der.clone()],
            signer,
        ));
        let kept = (ck.clone(), until);
        self.leaves.lock().unwrap().insert(host, kept);
        Ok(ck)
    }

    pub fn server_config(self: &Arc<Self>) -> Arc<rustls::ServerConfig> {
        let mut c = rustls::ServerConfig::builder_with_provider(Arc::new(crypto_provider()))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Resolver(self.clone())));
        c.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(c)
    }
}

#[derive(Debug)]
struct Resolver(Arc<Authority>);

impl ResolvesServerCert for Resolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?;
        match self.0.leaf(name) {
            Ok(k) => Some(k),
            Err(e) => {
                tracing::warn!("no certificate for {name}: {e:#}");
                None
            }
        }
    }
}

fn pem_to_der(pem: &str) -> Result<CertificateDer<'static>> {
    use rustls::pki_types::pem::PemObject;
    CertificateDer::from_pem_slice(pem.as_bytes()).context("ca.pem is not a PEM certificate")
}

/// Whether `ca.pem` was only half written: empty, zeros, or a certificate that begins and never
/// ends. Such a file is no certificate anybody could have trusted, so it may be made again; one
/// that is whole, or holds anything else, is never replaced.
fn is_cut(pem: &[u8]) -> bool {
    const BEGIN: &[u8] = b"-----BEGIN CERTIFICATE-----";
    const END: &[u8] = b"-----END CERTIFICATE-----";
    let skip = |b: &u8| *b == 0 || b.is_ascii_whitespace();
    let start = pem.iter().position(|b| !skip(b)).unwrap_or(pem.len());
    let end = pem.iter().rposition(|b| !skip(b)).map_or(start, |i| i + 1);
    let body = &pem[start..end];
    let begins = body.starts_with(BEGIN) || BEGIN.starts_with(body);
    begins && !body.windows(END.len()).any(|w| w == END)
}

/// The rustls crypto provider every TLS config of PhoeCord uses: `ring`.
///
/// rustls 0.23.48 deprecates `ring`'s provider because it has no post-quantum key exchange and
/// points to `aws-lc-rs`. PhoeCord stays on `ring` for now: `aws-lc-rs` is built from C (cmake and
/// NASM on Windows), which the installers, the MSRV build and the cross builds do not have. A move
/// to `aws-lc-rs` is its own task.
#[allow(deprecated)]
pub fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::client::WebPkiServerVerifier;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{ServerName, UnixTime};

    fn verifier(a: &Authority) -> Arc<WebPkiServerVerifier> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(a.ca_der.clone()).unwrap();
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), Arc::new(crypto_provider()))
            .build()
            .unwrap()
    }

    #[test]
    fn signs_discord_and_survives_reload() {
        let dir = std::env::temp_dir().join(format!("phoecord-ca-{}", std::process::id()));
        let a = Authority::load_or_create(&dir).unwrap();
        // Reloading from disk must give the same CA, and its leaves must chain to the saved ca.pem.
        let b = Authority::load_or_create(&dir).unwrap();
        assert_eq!(a.ca_der, b.ca_der);
        let v = verifier(&a);
        for host in ["discord.com", "gateway.discord.gg", "canary.discord.com"] {
            let leaf = b.leaf(host).unwrap();
            v.verify_server_cert(
                &leaf.cert[0],
                &[],
                &ServerName::try_from(host).unwrap(),
                &[],
                UnixTime::now(),
            )
            .unwrap_or_else(|e| panic!("{host}: {e}"));
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn only_a_half_written_ca_is_made_again() {
        let dir = std::env::temp_dir().join(format!("phoecord-ca-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = Authority::load_or_create(&dir).unwrap().ca_der;
        let pem = dir.join("ca.pem");
        let whole = std::fs::read(&pem).unwrap();
        for cut in [&b""[..], &[0; 32], &whole[..10], &whole[..whole.len() / 2]] {
            std::fs::write(&pem, cut).unwrap();
            let again = Authority::load_or_create(&dir).unwrap().ca_der;
            assert_ne!(again, first);
            assert_eq!(Authority::load(&dir).unwrap().ca_der, again);
        }
        // Whole but unusable (its key is damaged), or not ours to judge: an error, both files kept.
        std::fs::write(&pem, &whole).unwrap();
        std::fs::write(dir.join("ca.key"), "damaged").unwrap();
        assert!(Authority::load_or_create(&dir).is_err());
        assert_eq!(std::fs::read(&pem).unwrap(), whole);
        assert_eq!(std::fs::read(dir.join("ca.key")).unwrap(), b"damaged");
        std::fs::write(&pem, "something else").unwrap();
        assert!(Authority::load_or_create(&dir).is_err());
        assert_eq!(std::fs::read(&pem).unwrap(), b"something else");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_leaf_is_kept_and_renewed_before_it_ends() {
        let dir = std::env::temp_dir().join(format!("phoecord-ca-renew-{}", std::process::id()));
        let a = Authority::load_or_create(&dir).unwrap();
        let start = OffsetDateTime::now_utc();
        let first = a.leaf_at("discord.com", start).unwrap();
        let later = a.leaf_at("discord.com", start + Duration::days(59));
        assert!(Arc::ptr_eq(&first, &later.unwrap()));
        let day = start + Duration::days(61);
        let renewed = a.leaf_at("discord.com", day).unwrap();
        assert!(!Arc::ptr_eq(&first, &renewed));
        let after_the_first = (start + Duration::days(100)).unix_timestamp() as u64;
        verifier(&a)
            .verify_server_cert(
                &renewed.cert[0],
                &[],
                &ServerName::try_from("discord.com").unwrap(),
                &[],
                UnixTime::since_unix_epoch(std::time::Duration::from_secs(after_the_first)),
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn name_constraint_blocks_other_sites() {
        let dir = std::env::temp_dir().join(format!("phoecord-ca-nc-{}", std::process::id()));
        let a = Authority::load_or_create(&dir).unwrap();
        let leaf = a.leaf("example.com").unwrap();
        let r = verifier(&a).verify_server_cert(
            &leaf.cert[0],
            &[],
            &ServerName::try_from("example.com").unwrap(),
            &[],
            UnixTime::now(),
        );
        assert!(
            r.is_err(),
            "a certificate for example.com must not validate"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
