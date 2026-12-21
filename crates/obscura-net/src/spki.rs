//! Chrome-compatible SPKI allowlist for ignoring certificate errors.
//!
//! Mirrors Chromium's `--ignore-certificate-errors-spki-list`: a
//! comma-separated list of Base64-encoded SHA-256 SPKI fingerprints
//! (RFC 7469 section 2.4). When any certificate in the chain presented by the
//! server matches, certificate validation errors for that connection are
//! ignored. Other certificates are verified normally.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard};

use base64::Engine as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::{DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::client::configured_root_paths;
use crate::ObscuraNetError;

/// Environment variable equivalent of the CLI flag. Comma-separated
/// Base64-encoded SHA-256 SPKI fingerprints.
pub const IGNORE_CERTIFICATE_ERRORS_SPKI_LIST_ENV: &str =
    "OBSCURA_IGNORE_CERTIFICATE_ERRORS_SPKI_LIST";

/// Parsed allowlist of SHA-256 SPKI fingerprints. Clones share the same
/// underlying set so entries added at runtime (for example through MCP) are
/// visible to already-built HTTP clients and their TLS verifiers.
#[derive(Debug, Clone, Default)]
pub struct SpkiAllowList {
    hashes: Arc<RwLock<HashSet<[u8; 32]>>>,
}

impl PartialEq for SpkiAllowList {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.hashes, &other.hashes) {
            return true;
        }
        // Lock distinct instances in canonical address order so concurrent
        // comparisons cannot deadlock each other.
        if Arc::as_ptr(&self.hashes) <= Arc::as_ptr(&other.hashes) {
            let left = self.read_hashes();
            let right = other.read_hashes();
            *left == *right
        } else {
            let right = other.read_hashes();
            let left = self.read_hashes();
            *left == *right
        }
    }
}

impl Eq for SpkiAllowList {}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpkiListError {
    #[error("SPKI entry {index} is not valid Base64: {reason}")]
    InvalidBase64 { index: usize, reason: String },
    #[error("SPKI entry {index} decoded to {actual} bytes, expected 32 bytes (SHA-256)")]
    WrongLength { index: usize, actual: usize },
    #[error("{0} is not valid UTF-8")]
    NotUnicode(&'static str),
}

impl SpkiAllowList {
    fn read_hashes(&self) -> RwLockReadGuard<'_, HashSet<[u8; 32]>> {
        self.hashes.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_hashes(&self) -> std::sync::RwLockWriteGuard<'_, HashSet<[u8; 32]>> {
        self.hashes.write().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn is_empty(&self) -> bool {
        self.read_hashes().is_empty()
    }

    pub fn len(&self) -> usize {
        self.read_hashes().len()
    }

    /// Parse a comma-separated list of Base64-encoded SHA-256 SPKI
    /// fingerprints. Whitespace around entries and empty entries are ignored.
    pub fn parse(raw: &str) -> Result<Self, SpkiListError> {
        let hashes = parse_spki_hashes(raw)?;
        Ok(Self { hashes: Arc::new(RwLock::new(hashes)) })
    }

    /// Add one or more fingerprints from a comma-separated list to this
    /// shared allowlist. Returns the number of newly added fingerprints.
    /// Rejects the whole input, without mutating the list, if any entry is
    /// malformed.
    pub fn add_fingerprints(&self, raw: &str) -> Result<usize, SpkiListError> {
        let parsed = parse_spki_hashes(raw)?;
        let mut hashes = self.write_hashes();
        let before = hashes.len();
        hashes.extend(parsed);
        Ok(hashes.len() - before)
    }

    /// Read the allowlist from the environment variable. An unset or blank
    /// variable yields an empty allowlist.
    pub fn from_env() -> Result<Self, SpkiListError> {
        match std::env::var(IGNORE_CERTIFICATE_ERRORS_SPKI_LIST_ENV) {
            Ok(raw) if !raw.trim().is_empty() => Self::parse(&raw),
            Ok(_) => Ok(Self::default()),
            Err(std::env::VarError::NotPresent) => Ok(Self::default()),
            Err(std::env::VarError::NotUnicode(_)) => {
                Err(SpkiListError::NotUnicode(IGNORE_CERTIFICATE_ERRORS_SPKI_LIST_ENV))
            }
        }
    }

    /// Read the environment allowlist, logging and ignoring a malformed value
    /// instead of failing client construction.
    pub fn from_env_or_warn() -> Self {
        match Self::from_env() {
            Ok(list) => list,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "ignoring invalid {} environment variable",
                    IGNORE_CERTIFICATE_ERRORS_SPKI_LIST_ENV
                );
                Self::default()
            }
        }
    }

    pub fn contains_hash(&self, hash: &[u8; 32]) -> bool {
        self.read_hashes().contains(hash)
    }

    pub fn matches_cert_der(&self, cert_der: &[u8]) -> bool {
        spki_hash_from_cert_der(cert_der).is_some_and(|hash| self.contains_hash(&hash))
    }

    /// True when any certificate in the presented chain matches. The chain
    /// must contain DER-encoded certificates (leaf first).
    pub fn matches_chain<'a, I>(&self, chain: I) -> bool
    where
        I: IntoIterator<Item = &'a [u8]>,
    {
        let hashes = self.read_hashes();
        if hashes.is_empty() {
            return false;
        }
        chain
            .into_iter()
            .any(|cert| spki_hash_from_cert_der(cert).is_some_and(|hash| hashes.contains(&hash)))
    }
}

fn parse_spki_hashes(raw: &str) -> Result<HashSet<[u8; 32]>, SpkiListError> {
    let mut hashes = HashSet::new();
    for (index, entry) in raw.split(',').map(str::trim).filter(|s| !s.is_empty()).enumerate() {
        let bytes = decode_base64(entry).map_err(|reason| SpkiListError::InvalidBase64 {
            index,
            reason,
        })?;
        let hash: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
            SpkiListError::WrongLength { index, actual: bytes.len() }
        })?;
        hashes.insert(hash);
    }
    Ok(hashes)
}

fn decode_base64(value: &str) -> Result<Vec<u8>, String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    STANDARD
        .decode(value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
        .map_err(|error| error.to_string())
}

/// Compute the raw SHA-256 SPKI fingerprint of a DER certificate.
pub fn spki_hash_from_cert_der(cert_der: &[u8]) -> Option<[u8; 32]> {
    spki_der_from_cert_der(cert_der).map(|spki| {
        let digest = Sha256::digest(spki);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&digest);
        hash
    })
}

/// Extract the DER-encoded SubjectPublicKeyInfo from a DER-encoded X.509
/// certificate, including its SEQUENCE tag and length.
pub fn spki_der_from_cert_der(cert_der: &[u8]) -> Option<&[u8]> {
    let (cert, _) = read_tlv(cert_der)?;
    if cert.tag != 0x30 {
        return None;
    }
    let (tbs, _) = read_tlv(cert.value)?;
    if tbs.tag != 0x30 {
        return None;
    }

    let mut fields = tbs.value;
    let (first, rest) = read_tlv(fields)?;
    if first.tag == 0xA0 {
        // Optional EXPLICIT [0] version.
        fields = rest;
    }
    // Skip serialNumber, signature, issuer, validity and subject.
    let mut rest = fields;
    for _ in 0..5 {
        let (_, next) = read_tlv(rest)?;
        rest = next;
    }
    let (spki, _) = read_tlv(rest)?;
    (spki.tag == 0x30).then_some(spki.full)
}

struct Tlv<'a> {
    tag: u8,
    full: &'a [u8],
    value: &'a [u8],
}

fn read_tlv(input: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let tag = *input.first()?;
    let first_len = *input.get(1)?;
    let (len, header_len) = if first_len & 0x80 == 0 {
        (usize::from(first_len), 2)
    } else {
        let count = usize::from(first_len & 0x7F);
        if count == 0 || count > 4 {
            return None;
        }
        let mut len = 0usize;
        for &byte in input.get(2..2 + count)? {
            len = len.checked_mul(256)?.checked_add(usize::from(byte))?;
        }
        (len, 2 + count)
    };
    let end = header_len.checked_add(len)?;
    let full = input.get(..end)?;
    Some((
        Tlv { tag, full, value: &full[header_len..] },
        &input[end..],
    ))
}

/// Apply the shared SPKI allowlist verifier to a reqwest builder. Always
/// installs the wrapper so fingerprints added after the client is built take
/// effect for subsequent handshakes; an empty list verifies normally.
pub fn apply_spki_allow_list_to_reqwest_builder(
    builder: reqwest::ClientBuilder,
    allow_list: &SpkiAllowList,
) -> Result<reqwest::ClientBuilder, ObscuraNetError> {
    let config = build_rustls_client_config(allow_list)?;
    Ok(builder.use_preconfigured_tls(config))
}

fn build_rustls_client_config(
    allow_list: &SpkiAllowList,
) -> Result<rustls::ClientConfig, ObscuraNetError> {
    let provider = CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let roots = rustls_root_store();
    let inner = WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
        .build()
        .map_err(|error| {
            ObscuraNetError::Network(format!("failed to build TLS certificate verifier: {error}"))
        })?;
    let verifier = Arc::new(SpkiAllowListVerifier { inner, allow_list: allow_list.clone() });
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .map_err(|error| {
            ObscuraNetError::Network(format!("invalid TLS protocol configuration: {error}"))
        })?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.enable_sni = true;
    // The workspace builds reqwest without its `http2` feature, matching its
    // default Rustls configuration for HTTP/1.1.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

fn rustls_root_store() -> Arc<RootCertStore> {
    static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
    ROOTS
        .get_or_init(|| Arc::new(build_rustls_root_store()))
        .clone()
}

fn build_rustls_root_store() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for path in configured_root_paths() {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "failed to read CA certificate file");
                continue;
            }
        };
        let mut pem_certs = 0usize;
        for cert in CertificateDer::pem_slice_iter(&bytes) {
            match cert {
                Ok(cert) => {
                    pem_certs += 1;
                    if let Err(error) = roots.add(cert.into_owned()) {
                        tracing::warn!(%error, path = %path.display(), "failed to parse CA certificate");
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "failed to parse CA certificate file");
                }
            }
        }
        if pem_certs == 0 && !bytes.is_empty() {
            if let Err(error) = roots.add(CertificateDer::from(bytes)) {
                tracing::warn!(%error, path = %path.display(), "failed to parse CA certificate file");
            }
        }
    }
    roots
}

#[derive(Debug)]
struct SpkiAllowListVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    allow_list: SpkiAllowList,
}

impl ServerCertVerifier for SpkiAllowListVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let chain = std::iter::once(end_entity.as_ref())
            .chain(intermediates.iter().map(CertificateDer::as_ref));
        if self.allow_list.matches_chain(chain) {
            return Ok(ServerCertVerified::assertion());
        }
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;

    const TEST_CERT_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBqjCCAVGgAwIBAgIUEanxCotEpqKsIUJj/CaCCrkaonQwCgYIKoZIzj0EAwIw
HDEaMBgGA1UEAwwRc3BraS10ZXN0LmV4YW1wbGUwHhcNMjYxMjE4MjMxMzUwWhcN
MzYxMjE1MjMxMzUwWjAcMRowGAYDVQQDDBFzcGtpLXRlc3QuZXhhbXBsZTBZMBMG
ByqGSM49AgEGCCqGSM49AwEHA0IABPpqhhroo4xQPqAgW7PCO2Fa4XBVW45bTaFN
52LZdcVNy0NWDDdSKFx6+0yimyNkHbfPXfkP5KkQq/lVgKkSbo2jcTBvMB0GA1Ud
DgQWBBSuDwQ8n8lde2Yt2+Vfro8htL/OUjAfBgNVHSMEGDAWgBSuDwQ8n8lde2Yt
2+Vfro8htL/OUjAPBgNVHRMBAf8EBTADAQH/MBwGA1UdEQQVMBOCEXNwa2ktdGVz
dC5leGFtcGxlMAoGCCqGSM49BAMCA0cAMEQCIBiBaJDHIUtZa+Pm8UP2agLRFFAh
nwVZmq7dW3VtsH5IAiAkQtQSdhuwg7NsfFt2UGmjK6i185w1mn7d+hQJMqVmpQ==
-----END CERTIFICATE-----";

    const TEST_CERT_SPKI: &str = "Cw8lTC3fDj/Dlt2lPWg8UsdwmeLCRlWjJ7X+6jBQguo=";

    #[test]
    fn parses_chrome_style_spki_fingerprint_list() {
        let other = STANDARD.encode([7u8; 32]);
        let list = SpkiAllowList::parse(&format!(
            " {TEST_CERT_SPKI} , , {other} "
        ))
        .unwrap();
        assert!(!list.is_empty());
        assert!(list.matches_cert_der(
            CertificateDer::from_pem_slice(TEST_CERT_PEM.as_bytes())
                .unwrap()
                .as_ref()
        ));

        // Padding may be omitted, matching common openssl pipelines.
        let unpadded = TEST_CERT_SPKI.trim_end_matches('=');
        assert_eq!(SpkiAllowList::parse(unpadded).unwrap(), SpkiAllowList::parse(TEST_CERT_SPKI).unwrap());
        assert!(SpkiAllowList::parse(" , ").unwrap().is_empty());
    }

    #[test]
    fn rejects_invalid_spki_fingerprints() {
        assert!(matches!(
            SpkiAllowList::parse("not-base64!"),
            Err(SpkiListError::InvalidBase64 { index: 0, .. })
        ));
        let short = STANDARD.encode([1u8; 31]);
        assert!(matches!(
            SpkiAllowList::parse(&short),
            Err(SpkiListError::WrongLength { index: 0, actual: 31 })
        ));
        assert!(matches!(
            SpkiAllowList::parse(&format!("{TEST_CERT_SPKI}, not-base64!")),
            Err(SpkiListError::InvalidBase64 { index: 1, .. })
        ));
    }

    #[test]
    fn extracts_spki_fingerprint_from_certificate_matching_openssl() {
        let cert = CertificateDer::from_pem_slice(TEST_CERT_PEM.as_bytes()).unwrap();
        let hash = spki_hash_from_cert_der(cert.as_ref()).unwrap();
        assert_eq!(STANDARD.encode(hash), TEST_CERT_SPKI);

        let list = SpkiAllowList::parse(TEST_CERT_SPKI).unwrap();
        assert!(list.matches_cert_der(cert.as_ref()));
        // A different certificate's SPKI must not match.
        let other = [0xAAu8; 32];
        let other_list = SpkiAllowList::parse(&STANDARD.encode(other)).unwrap();
        assert!(!other_list.matches_cert_der(cert.as_ref()));
    }

    #[test]
    fn add_fingerprints_updates_shared_allowlist() {
        let cert = CertificateDer::from_pem_slice(TEST_CERT_PEM.as_bytes()).unwrap();
        let list = SpkiAllowList::default();
        let shared = list.clone();
        assert_eq!(list.len(), 0);
        assert_eq!(list.add_fingerprints(TEST_CERT_SPKI).unwrap(), 1);
        assert_eq!(list.add_fingerprints(TEST_CERT_SPKI).unwrap(), 0);
        assert_eq!(list.len(), 1);
        assert!(shared.matches_cert_der(cert.as_ref()));
        assert_eq!(list, shared);

        let original_len = list.len();
        assert!(list.add_fingerprints("not-base64!").is_err());
        assert_eq!(list.len(), original_len);
    }

    #[test]
    fn allows_match_on_certificate_in_chain() {
        let cert = CertificateDer::from_pem_slice(TEST_CERT_PEM.as_bytes()).unwrap();
        let list = SpkiAllowList::parse(TEST_CERT_SPKI).unwrap();
        let other = vec![0u8; 32];
        assert!(list.matches_chain([other.as_slice(), cert.as_ref()]));
        assert!(!list.matches_chain([other.as_slice()]));
    }
}
