//! The one place that starts a `reqwest` client builder.
//!
//! `reqwest` 0.13 has no TLS feature that keeps the 0.12 `rustls-tls` behaviour. Its `rustls`
//! feature brings `aws-lc-rs`, whose `OpenSSL` licence `deny.toml` does not allow. Its default
//! verifier reads the host CA store when a client is built, so a host without a CA bundle would
//! stop the service at startup. This module gives `reqwest` a complete rustls configuration
//! instead: the `ring` provider and the bundled `webpki-roots` trust anchors, as in 0.12.
//! It installs no process-wide provider.

use std::sync::Arc;

/// Builds a `reqwest` client with the TLS configuration of this crate.
///
/// `configure` sets the per-client options (timeouts, redirect policy). TLS options set there
/// (`min_tls_version`, `tls_sni`, extra roots, `danger_*`) have no effect: `reqwest` applies them
/// only to the configuration it builds itself, and this one is prebuilt. Do not use
/// `reqwest::Client::default()` either; it panics without a rustls configuration.
///
/// Returns `None` when the TLS configuration or the client cannot be built; callers map that to
/// their own redacted error.
pub(crate) fn build(
    configure: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
) -> Option<reqwest::Client> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    // This crate enables HTTP/1 only, so the client offers only HTTP/1.1.
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    #[expect(
        clippy::disallowed_methods,
        reason = "the one sanctioned construction site; it supplies the TLS configuration"
    )]
    let builder = reqwest::Client::builder();
    configure(builder.tls_backend_preconfigured(tls))
        .build()
        .ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_produces_a_client_without_reqwest_choosing_a_provider() {
        // With `rustls-no-provider`, a client that reqwest configures itself panics here.
        assert!(super::build(|builder| builder).is_some());
    }
}
