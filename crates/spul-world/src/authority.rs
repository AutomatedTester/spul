//! The certificates that let Spul answer in the name of any host
//! (`spec/services.md`, "Requests to the outside"). They are signed by one
//! that each [`Authority`] makes for itself. Its key stays in memory, and
//! only what Spul starts is told of it, through a file ([`Authority::file`])
//! that also has the certificates the machine trusts.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use base64::Engine as _;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose, SerialNumber,
};
use rustls::{
    crypto::CryptoProvider,
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
    ServerConfig,
};
use spul_protocol::tool::{ToolError, ToolResult};
use tempfile::TempDir;

/// A certificate Spul made to sign others with, and those it has signed.
pub struct Authority {
    issuer: CertifiedIssuer<'static, KeyPair>,
    /// The key of every certificate it signs.
    key: KeyPair,
    signed: Mutex<HashMap<Vec<String>, Arc<CertifiedKey>>>,
    /// What the machine trusts.
    trusted: Vec<CertificateDer<'static>>,
    dir: TempDir,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authority").finish_non_exhaustive()
    }
}

fn cannot(what: &str, why: impl std::fmt::Display) -> ToolError {
    ToolError::Internal(format!("cannot {what}: {why}"))
}

/// What both kinds of certificate have in common.
fn params(names: Vec<String>, called: &str) -> Result<CertificateParams, rcgen::Error> {
    let mut params = CertificateParams::new(names)?;
    // Valid whatever time a service's virtual clock shows.
    params.not_before = rcgen::date_time_ymd(1970, 1, 1);
    params.not_after = rcgen::date_time_ymd(9999, 12, 31);
    params.distinguished_name.remove(DnType::CommonName);
    params.distinguished_name.push(DnType::CommonName, called);
    Ok(params)
}

impl Authority {
    /// Makes a new one, and writes its file.
    pub fn new() -> ToolResult<Authority> {
        let failed = |e: rcgen::Error| cannot("make Spul's certificate", e);
        let key = KeyPair::generate().map_err(failed)?;
        let mut its = params(Vec::new(), "Spul, for what it starts").map_err(failed)?;
        its.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        // Python refuses one that does not say it signs others.
        its.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let authority = Authority {
            issuer: CertifiedIssuer::self_signed(its, key).map_err(failed)?,
            key: KeyPair::generate().map_err(failed)?,
            signed: Mutex::default(),
            trusted: trusted_here(),
            dir: tempfile::tempdir().map_err(|e| cannot("keep Spul's certificate", e))?,
        };
        authority.file()?;
        Ok(authority)
    }

    /// The certificates the machine trusts, less Spul's own.
    pub(crate) fn trusted(&self) -> &[CertificateDer<'static>] {
        &self.trusted
    }

    /// Its own certificate.
    pub fn certificate(&self) -> &CertificateDer<'static> {
        self.issuer.der()
    }

    /// A PEM file with its certificate and those the machine trusts. It is
    /// there until this is dropped, and written again if something cleaned
    /// it up.
    pub fn file(&self) -> ToolResult<PathBuf> {
        let file = self.dir.path().join("certificates.pem");
        if !file.exists() {
            let all = std::iter::once(self.certificate()).chain(&self.trusted);
            let text: String = all.map(|certificate| pem(certificate)).collect();
            let written =
                std::fs::create_dir_all(self.dir.path()).and_then(|()| std::fs::write(&file, text));
            written.map_err(|e| cannot("write the certificates to trust", e))?;
        }
        Ok(file)
    }

    /// How a server answers as `host`, or as the host its client names.
    pub fn answers_as(self: &Arc<Self>, host: &str) -> ToolResult<Arc<ServerConfig>> {
        let resolver = Names {
            authority: self.clone(),
            host: host.to_owned(),
        };
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| cannot("answer as another host", e))?;
        let mut config = config
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(resolver));
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }

    /// The certificate for `names`, made the first time they are asked for.
    fn sign(&self, names: BTreeSet<String>) -> Option<Arc<CertifiedKey>> {
        let names: Vec<String> = names.into_iter().collect();
        let mut signed = self.signed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(known) = signed.get(&names) {
            return Some(known.clone());
        }
        let mut its = params(names.clone(), "Spul").ok()?;
        its.use_authority_key_identifier_extension = true;
        its.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        its.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        // Made from the key otherwise, which they share: some clients take
        // two certificates with one number for a mistake.
        its.serial_number = Some(SerialNumber::from(signed.len() as u64 + 2));
        let certificate = its.signed_by(&self.key, &self.issuer).ok()?;
        let key = PrivateKeyDer::try_from(self.key.serialize_der()).ok()?;
        let key = provider().key_provider.load_private_key(key).ok()?;
        let made = Arc::new(CertifiedKey::new(vec![certificate.der().clone()], key));
        signed.insert(names, made.clone());
        Some(made)
    }
}

/// Finds the certificate for one tunnel.
#[derive(Debug)]
struct Names {
    authority: Arc<Authority>,
    /// The host the tunnel is to.
    host: String,
}

impl ResolvesServerCert for Names {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        // A client can ask for a tunnel to an address and mean a name.
        let named = hello.server_name().map(str::to_owned);
        let names = named.into_iter().chain([self.host.clone()]).collect();
        self.authority.sign(names)
    }
}

/// `ring` lacks the algorithms meant to outlast quantum computers. A test's
/// traffic does not need them, and the crate that has them takes far longer
/// to build.
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// What the machine trusts (`SSL_CERT_FILE` and `SSL_CERT_DIR` say what,
/// where they are set) and what the `NODE_EXTRA_CA_CERTS` Spul was started
/// with adds. A machine may trust nothing.
pub(crate) fn trusted_here() -> Vec<CertificateDer<'static>> {
    let mut trusted = rustls_native_certs::load_native_certs().certs;
    if let Some(extra) = std::env::var_os("NODE_EXTRA_CA_CERTS").filter(|f| !f.is_empty()) {
        trusted.extend(from_file(Path::new(&extra)));
    }
    let mut seen = std::collections::HashSet::new();
    trusted.retain(|certificate| seen.insert(certificate.clone()));
    trusted
}

fn from_file(file: &Path) -> Vec<CertificateDer<'static>> {
    let found = CertificateDer::pem_file_iter(file).into_iter().flatten();
    found.filter_map(Result::ok).collect()
}

fn pem(certificate: &CertificateDer<'_>) -> String {
    let text = base64::engine::general_purpose::STANDARD.encode(certificate);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let (line, after) = rest.split_at(rest.len().min(64));
        pem.push_str(line);
        pem.push('\n');
        rest = after;
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_file_has_its_certificate_first_and_comes_back() {
        let authority = Authority::new().unwrap();
        let file = authority.file().unwrap();
        let kept = from_file(&file);
        assert_eq!(kept.len(), 1 + authority.trusted.len());
        assert_eq!(&kept[0], authority.certificate());
        // As a cleaner of temporary files does.
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        assert_eq!(from_file(&authority.file().unwrap()), kept);
    }

    #[test]
    fn a_host_has_one_certificate_and_each_its_own_number() {
        let authority = Authority::new().unwrap();
        let sign = |names: &[&str]| {
            let names = names.iter().map(|n| (*n).to_owned()).collect();
            authority.sign(names).unwrap().cert[0].clone()
        };
        let mail = sign(&["api.mail.test"]);
        assert_eq!(mail, sign(&["api.mail.test"]));
        assert_ne!(mail, sign(&["api.pay.test"]));
        assert_ne!(mail, sign(&["203.0.113.7", "api.mail.test"]));
    }
}
