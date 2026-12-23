//! The start of a rustls client configuration, over ring and with the
//! protocol versions rustls enables by default.

use rustls::client::WantsClientCert;
use rustls::client::danger::ServerCertVerifier;
use rustls::{ClientConfig, ConfigBuilder};
use std::sync::Arc;

/// A client configuration that leaves the certificate to `verifier`.
pub fn client_verifying_with(
    verifier: Arc<dyn ServerCertVerifier>,
) -> ConfigBuilder<ClientConfig, WantsClientCert> {
    // deprecated from rustls 0.23.48, only for having no post-quantum key exchange
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
}
