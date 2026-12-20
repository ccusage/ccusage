// NOTE(2026-10-18, #1927): The rustls ring provider's key loader keeps signing code in the binary. Assemble a provider that only verifies servers.
// NOTE(2026-10-18, #1927): Both pricing hosts negotiated TLS 1.3 with X25519. Offer those alone to omit unused cipher suites and key exchanges.
// NOTE(2026-10-18, #1927): The CA/Browser Forum Baseline Requirements exclude Ed25519 keys. Omit Ed25519 verification for publicly trusted chains and their server signatures.

use std::{fmt::Display, fs, io, path::Path, sync::Arc};

use ccusage_cli::environment::Environment;
use rustls::{
    SignatureScheme,
    crypto::{
        CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom, WebPkiSupportedAlgorithms, ring,
    },
    pki_types::PrivateKeyDer,
    sign::SigningKey,
};
use ureq::tls::{PemItem, RootCerts, TlsConfig};
use webpki::ring as algs;

pub(super) fn config() -> io::Result<TlsConfig> {
    Ok(TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(provider()))
        .root_certs(root_certs()?)
        .build())
}

fn root_certs() -> io::Result<RootCerts> {
    match Environment::current().var_os("SSL_CERT_FILE") {
        Some(path) if !path.is_empty() => certificate_bundle(Path::new(&path)),
        _ => Ok(RootCerts::PlatformVerifier),
    }
}

fn certificate_bundle(path: &Path) -> io::Result<RootCerts> {
    let pem = fs::read(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot read SSL_CERT_FILE {}: {error}", path.display()),
        )
    })?;
    let mut certificates = Vec::new();
    for item in ureq::tls::parse_pem(&pem) {
        match item {
            Ok(PemItem::Certificate(certificate)) => certificates.push(certificate),
            Ok(_) => {}
            Err(error) => return Err(unusable_bundle(path, error)),
        }
    }
    if certificates.is_empty() {
        return Err(unusable_bundle(path, "no certificates found"));
    }
    Ok(RootCerts::new_with_certs(&certificates))
}

fn unusable_bundle(path: &Path, problem: impl Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "SSL_CERT_FILE {} is not a usable PEM bundle: {problem}",
            path.display()
        ),
    )
}

pub(super) fn provider() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: vec![
            ring::cipher_suite::TLS13_AES_256_GCM_SHA384,
            ring::cipher_suite::TLS13_AES_128_GCM_SHA256,
            ring::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        ],
        kx_groups: vec![ring::kx_group::X25519],
        signature_verification_algorithms: SIGNATURE_ALGORITHMS,
        secure_random: &VerifyOnly,
        key_provider: &VerifyOnly,
    }
}

static SIGNATURE_ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        algs::ECDSA_P256_SHA256,
        algs::ECDSA_P256_SHA384,
        algs::ECDSA_P384_SHA256,
        algs::ECDSA_P384_SHA384,
        algs::RSA_PSS_2048_8192_SHA256_LEGACY_KEY,
        algs::RSA_PSS_2048_8192_SHA384_LEGACY_KEY,
        algs::RSA_PSS_2048_8192_SHA512_LEGACY_KEY,
        algs::RSA_PKCS1_2048_8192_SHA256,
        algs::RSA_PKCS1_2048_8192_SHA384,
        algs::RSA_PKCS1_2048_8192_SHA512,
        algs::RSA_PKCS1_2048_8192_SHA256_ABSENT_PARAMS,
        algs::RSA_PKCS1_2048_8192_SHA384_ABSENT_PARAMS,
        algs::RSA_PKCS1_2048_8192_SHA512_ABSENT_PARAMS,
    ],
    mapping: &[
        (
            SignatureScheme::ECDSA_NISTP384_SHA384,
            &[algs::ECDSA_P384_SHA384],
        ),
        (
            SignatureScheme::ECDSA_NISTP256_SHA256,
            &[algs::ECDSA_P256_SHA256],
        ),
        (
            SignatureScheme::RSA_PSS_SHA512,
            &[algs::RSA_PSS_2048_8192_SHA512_LEGACY_KEY],
        ),
        (
            SignatureScheme::RSA_PSS_SHA384,
            &[algs::RSA_PSS_2048_8192_SHA384_LEGACY_KEY],
        ),
        (
            SignatureScheme::RSA_PSS_SHA256,
            &[algs::RSA_PSS_2048_8192_SHA256_LEGACY_KEY],
        ),
        // NOTE(2026-11-16, rustls 0.23.46): The ClientHello advertises these schemes in signature_algorithms and omits signature_algorithms_cert. Keep the PKCS#1 schemes for certificate-chain signatures even though TLS 1.3 CertificateVerify excludes them.
        (
            SignatureScheme::RSA_PKCS1_SHA512,
            &[algs::RSA_PKCS1_2048_8192_SHA512],
        ),
        (
            SignatureScheme::RSA_PKCS1_SHA384,
            &[algs::RSA_PKCS1_2048_8192_SHA384],
        ),
        (
            SignatureScheme::RSA_PKCS1_SHA256,
            &[algs::RSA_PKCS1_2048_8192_SHA256],
        ),
    ],
};

#[derive(Debug)]
struct VerifyOnly;

impl SecureRandom for VerifyOnly {
    fn fill(&self, buf: &mut [u8]) -> Result<(), GetRandomFailed> {
        use ::ring::rand::SecureRandom as _;

        ::ring::rand::SystemRandom::new()
            .fill(buf)
            .map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for VerifyOnly {
    fn load_private_key(
        &self,
        _key_der: PrivateKeyDer<'static>,
    ) -> Result<Arc<dyn SigningKey>, rustls::Error> {
        Err(rustls::Error::General(
            "the pricing client does not present certificates".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::{io, sync::Arc};

    use ccusage_cli::environment::Environment;
    use ccusage_test_support::Fixture;
    use rustls::{ClientConfig, pki_types::PrivateKeyDer};
    use ureq::tls::RootCerts;

    use super::{config, provider};

    const TEST_CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tls/ca.pem");
    const TEST_SERVER_KEY: &str = include_str!("../../tests/fixtures/tls/server-key.pem");

    #[test]
    fn trusts_the_platform_roots_without_ssl_cert_file() {
        let config = Environment::with_vars([("SSL_CERT_FILE", None)])
            .run(config)
            .expect("platform roots need no bundle");

        assert!(matches!(config.root_certs(), RootCerts::PlatformVerifier));
    }

    #[test]
    fn trusts_only_the_ssl_cert_file_bundle_when_set() {
        let config = Environment::with_var("SSL_CERT_FILE", TEST_CA)
            .run(config)
            .expect("the test CA bundle is usable");

        assert!(
            matches!(config.root_certs(), RootCerts::Specific(certs) if certs.len() == 1),
            "the bundle's one certificate must replace the platform roots"
        );
    }

    #[test]
    fn rejects_an_unusable_ssl_cert_file() {
        struct Case {
            name: &'static str,
            contents: Option<&'static str>,
            kind: io::ErrorKind,
        }
        let fixture = Fixture::new();
        for case in [
            Case {
                name: "missing.pem",
                contents: None,
                kind: io::ErrorKind::NotFound,
            },
            Case {
                name: "empty.pem",
                contents: Some(""),
                kind: io::ErrorKind::InvalidData,
            },
            Case {
                name: "key-only.pem",
                contents: Some(TEST_SERVER_KEY),
                kind: io::ErrorKind::InvalidData,
            },
            Case {
                name: "malformed.pem",
                contents: Some("-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n"),
                kind: io::ErrorKind::InvalidData,
            },
        ] {
            let path = match case.contents {
                Some(contents) => fixture.write_file(case.name, contents),
                None => fixture.path(case.name),
            };

            let error = Environment::with_var("SSL_CERT_FILE", &path)
                .run(config)
                .expect_err(case.name);

            assert_eq!(error.kind(), case.kind, "{}", case.name);
            assert!(
                error.to_string().contains(&path.display().to_string()),
                "{}: {error}",
                case.name
            );
        }
    }

    #[test]
    fn provider_builds_a_client_config_but_loads_no_keys() {
        let provider = provider();
        assert!(
            provider
                .key_provider
                .load_private_key(PrivateKeyDer::Pkcs8(Vec::new().into()))
                .is_err()
        );
        assert!(
            ClientConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .is_ok(),
            "rustls must accept the provider"
        );
    }

    #[test]
    fn provider_cannot_negotiate_tls_1_2() {
        assert!(
            ClientConfig::builder_with_provider(Arc::new(provider()))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .is_err()
        );
    }
}
