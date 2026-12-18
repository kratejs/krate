//! A plain HTTPS GET for tools that download public files (the migrator's
//! Google font self-hosting): rustls with ring and the OS roots, as the
//! icon client uses.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

/// GETs url with the user agent, following redirects, and returns the
/// status and at most `limit` bytes of the body.
#[allow(deprecated)]
pub fn get(
    url: &str,
    user_agent: &str,
    timeout: Duration,
    limit: u64,
) -> Result<(u16, Vec<u8>), String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(crate::icons::root_certs())
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(timeout))
        .max_redirects(10)
        .http_status_as_error(false)
        .user_agent(user_agent)
        .build()
        .new_agent();
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(limit)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    Ok((status, body))
}
