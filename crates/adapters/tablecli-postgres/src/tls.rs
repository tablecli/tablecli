//! TLS for Postgres connections with rustls (ring provider, platform roots).
//!
//! `sslmode` follows libpq: `prefer`/`require` encrypt without verifying the
//! server certificate; `verify-full` verifies the chain and host name.

use std::str::FromStr;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tablecli_core::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SslMode {
    Disable,
    Prefer,
    Require,
    VerifyFull,
}

impl FromStr for SslMode {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "disable" => Self::Disable,
            "prefer" | "allow" => Self::Prefer,
            "require" => Self::Require,
            "verify-full" | "verify-ca" => Self::VerifyFull,
            other => return Err(Error::config(format!("unknown sslmode `{other}`"))),
        })
    }
}

impl SslMode {
    pub(crate) fn to_driver(self) -> tokio_postgres::config::SslMode {
        use tokio_postgres::config::SslMode as M;
        match self {
            Self::Disable => M::Disable,
            Self::Prefer => M::Prefer,
            Self::Require | Self::VerifyFull => M::Require,
        }
    }
}

/// `channel_binding`, as libpq: whether SCRAM authentication binds itself
/// to the TLS session (`tls-server-end-point`), so a man in the middle
/// holding another certificate can't relay the login. `require` fails a
/// connection without TLS, or whose server authenticates another way
/// (password, md5, trust) or doesn't offer `SCRAM-SHA-256-PLUS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelBinding {
    Disable,
    Prefer,
    Require,
}

impl FromStr for ChannelBinding {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "disable" => Self::Disable,
            "prefer" => Self::Prefer,
            "require" => Self::Require,
            other => {
                return Err(Error::config(format!(
                    "unknown channel_binding `{other}` (disable, prefer or require)"
                )));
            }
        })
    }
}

impl ChannelBinding {
    pub(crate) fn to_driver(self) -> tokio_postgres::config::ChannelBinding {
        use tokio_postgres::config::ChannelBinding as B;
        match self {
            Self::Disable => B::Disable,
            Self::Prefer => B::Prefer,
            Self::Require => B::Require,
        }
    }
}

pub(crate) type TlsConnector = tokio_postgres_rustls::MakeRustlsConnect;

impl SslMode {
    fn client_config(self) -> Result<ClientConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::Connect(format!("TLS setup failed: {e}")))?;
        let config = if self == Self::VerifyFull {
            let mut roots = RootCertStore::empty();
            let native = rustls_native_certs::load_native_certs();
            for cert in native.certs {
                // Skip certificates rustls cannot parse rather than failing.
                let _ = roots.add(cert);
            }
            if roots.is_empty() {
                return Err(Error::Connect(
                    "no trusted root certificates found on this system".into(),
                ));
            }
            builder.with_root_certificates(roots).with_no_client_auth()
        } else {
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(NoVerification))
                .with_no_client_auth()
        };
        Ok(config)
    }
}

/// Builds the connector for `mode` (not used for `disable`).
pub(crate) fn connector(mode: SslMode) -> Result<TlsConnector> {
    Ok(TlsConnector::new(mode.client_config()?))
}

/// Accepts any server certificate: libpq's `require` semantics (encryption
/// against passive eavesdropping, no protection against active MITM). Handshake
/// signatures are still checked so the session keys are genuine.
#[derive(Debug)]
struct NoVerification;

impl ServerCertVerifier for NoVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
