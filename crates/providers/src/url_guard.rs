//! URL safety checks shared by providers and the downloader.

use std::net::IpAddr;

use kickdl_core::{redact_url, AppError, Result};
use url::{Host, Url};

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => {
            let lower = domain.to_ascii_lowercase();
            lower == "localhost" || lower.ends_with(".localhost")
        }
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_link_local()
                || v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Validate a resolved or redirected URL.
///
/// Remote inputs must use HTTPS. Private network destinations are blocked
/// unless the URL is loopback and the explicit fixture mode is enabled.
pub fn validate_remote_url(input: &str, allow_loopback_http: bool) -> Result<Url> {
    let url =
        Url::parse(input).map_err(|_| AppError::invalid_request("source is not a valid URL"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AppError::invalid_request(
            "URLs with embedded credentials are not accepted",
        ));
    }
    let host = url
        .host()
        .ok_or_else(|| AppError::invalid_request("URL has no host"))?;
    let loopback = is_loopback_host(&host);
    match url.scheme() {
        "https" => {}
        "http" => {
            if !(allow_loopback_http && loopback) {
                return Err(AppError::invalid_request(
                    "only HTTPS URLs are allowed; loopback HTTP needs explicit fixture mode",
                ));
            }
        }
        other => {
            return Err(AppError::invalid_request(format!(
                "URL scheme '{other}' is not allowed"
            )));
        }
    }
    if let Host::Ipv4(ip) = host {
        if is_private_ip(IpAddr::V4(ip)) && !(allow_loopback_http && ip.is_loopback()) {
            return Err(AppError::invalid_request(format!(
                "private network destination {} is blocked",
                redact_url(url.as_str())
            )));
        }
    }
    if let Host::Ipv6(ip) = host {
        if is_private_ip(IpAddr::V6(ip)) && !(allow_loopback_http && ip.is_loopback()) {
            return Err(AppError::invalid_request(format!(
                "private network destination {} is blocked",
                redact_url(url.as_str())
            )));
        }
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_unsafe_urls() {
        assert!(validate_remote_url("http://127.0.0.1:8787/vod.m3u8", false).is_err());
        assert!(validate_remote_url("http://127.0.0.1:8787/vod.m3u8", true).is_ok());
        assert!(validate_remote_url("https://example.com/a", false).is_ok());
        assert!(validate_remote_url("http://example.com/a", false).is_err());
        assert!(validate_remote_url("https://192.168.1.5/a", false).is_err());
        assert!(validate_remote_url("https://10.0.0.1/a", false).is_err());
        assert!(validate_remote_url("https://user:pw@example.com/a", false).is_err());
        assert!(validate_remote_url("ftp://example.com/a", false).is_err());
        assert!(validate_remote_url("http://localhost:8787/a", true).is_ok());
    }
}
