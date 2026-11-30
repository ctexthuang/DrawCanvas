//! Remote media URL policy and response-size guard.
//!
//! Contract source: `docs/migration/core-contracts.md` §2 I7, §4.7, §6.4 A8.
//!
//! Mirrors the Electron checks in `remote-media-url.ts` for HTTPS-only, no
//! userinfo, public hosts, and bounded bodies, and adds redirect re-validation.
//!
//! **Gap, deliberate:** hostname/DNS validation here is textual. A hostname that
//! resolves to a private address (DNS rebinding) can only be rejected by the
//! HTTP adapter after resolution/connect. That must be implemented and tested in
//! stage 3; this module does not claim to cover it.

use crate::error::{DesktopError, ErrorCode, ErrorDetail};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const MAX_MEDIA_URL_LENGTH: usize = 4_096;
/// Electron allows at most 4 redirect responses before the final response
/// (`image-generation-client.ts:14,554`).
pub const MAX_REDIRECTS: usize = 4;
/// Generic provider JSON response bound (`image-generation-client.ts:12`).
pub const MAX_PROVIDER_RESPONSE_BYTES: u64 = 40 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaUrl {
    host: String,
    port: Option<u16>,
    authority: String,
    path_and_query: String,
    raw: String,
}

impl MediaUrl {
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn authority(&self) -> &str {
        &self.authority
    }

    pub fn path_and_query(&self) -> &str {
        &self.path_and_query
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    fn origin(&self) -> String {
        format!("https://{}", self.authority)
    }

    fn path_without_query(&self) -> &str {
        self.path_and_query
            .split_once('?')
            .map(|(path, _)| path)
            .unwrap_or(&self.path_and_query)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetPolicyError {
    EmptyUrl,
    TooLong,
    UnsupportedScheme,
    MissingAuthority,
    UserInfo,
    InvalidHost,
    NonPublicHost,
    InvalidPort,
    ControlCharacter,
    InvalidRedirect,
    TooManyRedirects,
    ResponseTooLarge,
}

impl NetPolicyError {
    /// Map a policy failure to the desktop envelope. A provider-supplied bad
    /// URL is a provider response problem, not a local connection error.
    pub fn to_desktop_error(self) -> DesktopError {
        match self {
            NetPolicyError::ResponseTooLarge => DesktopError::new(
                ErrorCode::ProviderInvalidResponse,
                Some(ErrorDetail::ResponseTooLarge),
                "服务商返回的数据超过大小上限",
            ),
            NetPolicyError::TooManyRedirects => DesktopError::new(
                ErrorCode::ProviderInvalidResponse,
                None,
                "远端媒体重定向次数过多",
            ),
            _ => DesktopError::new(
                ErrorCode::ProviderInvalidResponse,
                None,
                "远端媒体地址不符合安全策略",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostKind {
    Dns,
    Ipv4,
    Ipv6,
}

/// Validate a remote media URL. The returned value is reconstructed from the
/// validated parts, so the caller never passes an unchecked string downstream.
pub fn validate_media_url(raw: &str) -> Result<MediaUrl, NetPolicyError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(NetPolicyError::EmptyUrl);
    }
    if raw.len() > MAX_MEDIA_URL_LENGTH {
        return Err(NetPolicyError::TooLong);
    }
    if raw.chars().any(|ch| ch.is_control() || ch == ' ') {
        return Err(NetPolicyError::ControlCharacter);
    }
    let rest = raw
        .get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("https://"))
        .map(|_| &raw[8..])
        .ok_or(NetPolicyError::UnsupportedScheme)?;
    if rest.is_empty() {
        return Err(NetPolicyError::MissingAuthority);
    }

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    if authority.is_empty() {
        return Err(NetPolicyError::MissingAuthority);
    }
    if authority.contains('@') {
        return Err(NetPolicyError::UserInfo);
    }

    let (raw_host, bracketed, port) = split_authority(authority)?;
    let (host, kind) = normalize_host(&raw_host, bracketed)?;
    if !is_public_host(&host, kind) {
        return Err(NetPolicyError::NonPublicHost);
    }

    let path_and_query = normalize_path(tail);
    let host_for_authority = match kind {
        HostKind::Ipv6 => format!("[{host}]"),
        HostKind::Dns | HostKind::Ipv4 => host.clone(),
    };
    let authority = match port {
        Some(port) => format!("{host_for_authority}:{port}"),
        None => host_for_authority,
    };
    let raw = format!("https://{authority}{path_and_query}");

    Ok(MediaUrl {
        host,
        port,
        authority,
        path_and_query,
        raw,
    })
}

fn split_authority(authority: &str) -> Result<(String, bool, Option<u16>), NetPolicyError> {
    if let Some(rest) = authority.strip_prefix('[') {
        let close = rest.find(']').ok_or(NetPolicyError::InvalidHost)?;
        let host = &rest[..close];
        if host.is_empty() {
            return Err(NetPolicyError::InvalidHost);
        }
        let after = &rest[close + 1..];
        let port = if let Some(port) = after.strip_prefix(':') {
            Some(parse_port(port)?)
        } else if after.is_empty() {
            None
        } else {
            return Err(NetPolicyError::InvalidHost);
        };
        return Ok((host.to_string(), true, port));
    }

    if authority.contains('[') || authority.contains(']') {
        return Err(NetPolicyError::InvalidHost);
    }
    match authority.matches(':').count() {
        0 => Ok((authority.to_string(), false, None)),
        1 => {
            let (host, port) = authority
                .split_once(':')
                .ok_or(NetPolicyError::InvalidHost)?;
            if host.is_empty() {
                return Err(NetPolicyError::InvalidHost);
            }
            Ok((host.to_string(), false, Some(parse_port(port)?)))
        }
        // Unbracketed IPv6 is not a valid absolute URL authority here.
        _ => Err(NetPolicyError::InvalidHost),
    }
}

fn parse_port(value: &str) -> Result<u16, NetPolicyError> {
    if value.is_empty() || value.len() > 5 || !value.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(NetPolicyError::InvalidPort);
    }
    let port: u16 = value.parse().map_err(|_| NetPolicyError::InvalidPort)?;
    if port == 0 {
        return Err(NetPolicyError::InvalidPort);
    }
    Ok(port)
}

fn normalize_host(raw: &str, bracketed: bool) -> Result<(String, HostKind), NetPolicyError> {
    if bracketed {
        let ip: Ipv6Addr = raw.parse().map_err(|_| NetPolicyError::InvalidHost)?;
        return Ok((ip.to_string(), HostKind::Ipv6));
    }
    if let Ok(ip) = raw.parse::<Ipv4Addr>() {
        return Ok((ip.to_string(), HostKind::Ipv4));
    }
    // Reject ambiguous numeric forms that a later resolver might reinterpret as
    // IPv4 (`127.1`, `0177.0.0.1`, `0x7f.0.0.1`, `1.2.3.999`, ...). A hostname
    // whose every component is numeric is never a legitimate media host here.
    if looks_like_ambiguous_ipv4(raw) {
        return Err(NetPolicyError::InvalidHost);
    }
    if raw.contains(':') {
        return Err(NetPolicyError::InvalidHost);
    }

    let host = raw.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 {
        return Err(NetPolicyError::InvalidHost);
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(NetPolicyError::InvalidHost);
        }
        if label.starts_with('-')
            || label.ends_with('-')
            || !label
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        {
            return Err(NetPolicyError::InvalidHost);
        }
    }
    Ok((host, HostKind::Dns))
}

/// True when every dot-separated component is decimal or `0x`-prefixed hex.
/// Canonical dotted-quad addresses were already parsed above, so reaching this
/// with a numeric host means a non-standard representation.
fn looks_like_ambiguous_ipv4(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    host.split('.').all(|part| {
        !part.is_empty()
            && (part.chars().all(|ch| ch.is_ascii_digit())
                || (part.len() > 2
                    && (part.starts_with("0x") || part.starts_with("0X"))
                    && part[2..].chars().all(|ch| ch.is_ascii_hexdigit())))
    })
}

fn is_public_host(host: &str, kind: HostKind) -> bool {
    match kind {
        HostKind::Ipv4 | HostKind::Ipv6 => host
            .parse::<IpAddr>()
            .map(|ip| !is_non_public_ip(ip))
            .unwrap_or(false),
        HostKind::Dns => {
            if !host.contains('.') || host == "localhost" {
                return false;
            }
            ![".localhost", ".local", ".lan", ".internal", ".localdomain"]
                .iter()
                .any(|suffix| host.ends_with(suffix))
        }
    }
}

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_non_public_ipv4(ip),
        IpAddr::V6(ip) => is_non_public_ipv6(ip),
    }
}

fn is_non_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let [first, second, third, _] = octets;
    first == 0
        || first == 10
        || first == 127
        || first >= 224
        || (first == 100 && (64..=127).contains(&second))
        || (first == 169 && second == 254)
        || (first == 172 && (16..=31).contains(&second))
        || (first == 192 && second == 0 && (third == 0 || third == 2))
        || (first == 192 && second == 168)
        || (first == 198 && (second == 18 || second == 19))
        || (first == 198 && second == 51 && third == 100)
        || (first == 203 && second == 0 && third == 113)
}

fn is_non_public_ipv6(ip: Ipv6Addr) -> bool {
    // Covers `::`, `::1`, IPv4-mapped and IPv4-compatible addresses.
    if let Some(v4) = ip.to_ipv4() {
        return is_non_public_ipv4(v4);
    }
    let segments = ip.segments();
    (segments[0] & 0xfe00) == 0xfc00 // fc00::/7 unique-local
        || (segments[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (segments[0] & 0xff00) == 0xff00 // ff00::/8 multicast
        || (segments[0] == 0x2001 && segments[1] == 0x0db8) // 2001:db8::/32
}

fn normalize_path(tail: &str) -> String {
    let without_fragment = tail.split('#').next().unwrap_or("");
    if without_fragment.is_empty() {
        "/".to_string()
    } else if without_fragment.starts_with('/') {
        without_fragment.to_string()
    } else {
        // `tail` can start with `?` when there is no path component.
        format!("/{without_fragment}")
    }
}

/// Re-validate one redirect target against the current URL (including relative
/// references supported by the old `new URL(location, current)` behavior).
pub fn resolve_redirect(base: &MediaUrl, location: &str) -> Result<MediaUrl, NetPolicyError> {
    let location = location.trim();
    if location.is_empty() {
        return Err(NetPolicyError::InvalidRedirect);
    }
    if location.len() > MAX_MEDIA_URL_LENGTH {
        return Err(NetPolicyError::TooLong);
    }
    if location.chars().any(|ch| ch.is_control() || ch == ' ') {
        return Err(NetPolicyError::ControlCharacter);
    }

    let candidate = if location
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        location.to_string()
    } else if location.starts_with("//") {
        format!("https:{location}")
    } else if location.contains("://") {
        // Any other absolute scheme is rejected by validate_media_url, but do
        // not attempt to reinterpret it as a path.
        return Err(NetPolicyError::UnsupportedScheme);
    } else if location.starts_with('/') {
        format!("{}{}", base.origin(), location)
    } else if location.starts_with('?') {
        format!(
            "https://{}{}{}",
            base.authority,
            base.path_without_query(),
            location
        )
    } else {
        let directory = base
            .path_without_query()
            .rsplit_once('/')
            .map(|(directory, _)| directory)
            .unwrap_or("");
        format!("https://{}{}/{}", base.authority, directory, location)
    };
    validate_media_url(&candidate)
}

/// Validate a start URL plus each redirect location, enforcing the hop limit.
pub fn validate_redirect_chain(
    start: &str,
    locations: &[&str],
) -> Result<Vec<MediaUrl>, NetPolicyError> {
    if locations.len() > MAX_REDIRECTS {
        return Err(NetPolicyError::TooManyRedirects);
    }
    let mut current = validate_media_url(start)?;
    let mut chain = vec![current.clone()];
    for location in locations {
        current = resolve_redirect(&current, location)?;
        chain.push(current.clone());
    }
    Ok(chain)
}

/// Streaming response-size guard for the future HTTP adapter.
#[derive(Debug, Clone)]
pub struct BoundedBody {
    limit: u64,
    seen: u64,
}

impl BoundedBody {
    pub fn new(limit: u64) -> Self {
        Self { limit, seen: 0 }
    }

    /// Reject early when a declared Content-Length is already too large.
    pub fn declare(&self, content_length: Option<u64>) -> Result<(), NetPolicyError> {
        match content_length {
            Some(declared) if declared > self.limit => Err(NetPolicyError::ResponseTooLarge),
            _ => Ok(()),
        }
    }

    /// Account one received chunk; rejects as soon as the cap is crossed.
    pub fn observe(&mut self, chunk_len: usize) -> Result<(), NetPolicyError> {
        self.seen = self
            .seen
            .checked_add(chunk_len as u64)
            .ok_or(NetPolicyError::ResponseTooLarge)?;
        if self.seen > self.limit {
            return Err(NetPolicyError::ResponseTooLarge);
        }
        Ok(())
    }

    pub fn seen(&self) -> u64 {
        self.seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_https_public_host() {
        let url = validate_media_url("https://media.example.com/a/b.png?x=1#frag").unwrap();
        assert_eq!(url.host(), "media.example.com");
        assert_eq!(url.port(), None);
        assert_eq!(url.authority(), "media.example.com");
        assert_eq!(url.path_and_query(), "/a/b.png?x=1");
        assert_eq!(url.as_str(), "https://media.example.com/a/b.png?x=1");
    }

    #[test]
    fn accepts_public_ip_literals_and_ports() {
        assert!(validate_media_url("https://8.8.8.8/x").is_ok());
        assert!(validate_media_url("https://[2001:4860:4860::8888]/x").is_ok());
        let url = validate_media_url("https://media.example.com:8443/x").unwrap();
        assert_eq!(url.port(), Some(8443));
        assert_eq!(url.authority(), "media.example.com:8443");
    }

    #[test]
    fn rejects_unsafe_schemes_and_userinfo() {
        assert_eq!(
            validate_media_url("http://media.example.com/x").unwrap_err(),
            NetPolicyError::UnsupportedScheme
        );
        assert_eq!(
            validate_media_url("https://user:pass@media.example.com/x").unwrap_err(),
            NetPolicyError::UserInfo
        );
        assert_eq!(
            validate_media_url("ftp://media.example.com/x").unwrap_err(),
            NetPolicyError::UnsupportedScheme
        );
    }

    #[test]
    fn rejects_non_public_hosts() {
        for url in [
            "https://localhost/x",
            "https://app.localhost/x",
            "https://printer.local/x",
            "https://host.lan/x",
            "https://host.internal/x",
            "https://intranet/x",
            "https://127.0.0.1/x",
            "https://10.1.2.3/x",
            "https://172.16.0.1/x",
            "https://192.168.1.1/x",
            "https://169.254.1.1/x",
            "https://100.64.0.1/x",
            "https://[::1]/x",
            "https://[fd00::1]/x",
            "https://[fe80::1]/x",
            "https://[::ffff:10.0.0.1]/x",
        ] {
            assert_eq!(
                validate_media_url(url).unwrap_err(),
                NetPolicyError::NonPublicHost,
                "expected rejection for {url}"
            );
        }
    }

    #[test]
    fn rejects_ambiguous_nonstandard_ipv4_forms() {
        for url in [
            "https://127.1/x",
            "https://0177.0.0.1/x",
            "https://0x7f.0.0.1/x",
            "https://1.2.3.999/x",
            "https://1.2.3/x",
            "https://1.2.3.4.5/x",
        ] {
            assert_eq!(
                validate_media_url(url).unwrap_err(),
                NetPolicyError::InvalidHost,
                "expected ambiguous numeric rejection for {url}"
            );
        }
        // Public canonical dotted-quads must still pass.
        assert!(validate_media_url("https://8.8.8.8/x").is_ok());
        assert!(validate_media_url("https://1.1.1.1/x").is_ok());
        // A normal domain containing digits is not an IPv4 attempt.
        assert!(validate_media_url("https://123.example.com/x").is_ok());
    }

    #[test]
    fn rejects_malformed_urls() {
        assert_eq!(
            validate_media_url("").unwrap_err(),
            NetPolicyError::EmptyUrl
        );
        assert_eq!(
            validate_media_url("https://").unwrap_err(),
            NetPolicyError::MissingAuthority
        );
        assert_eq!(
            validate_media_url("https://media.example.com:0/x").unwrap_err(),
            NetPolicyError::InvalidPort
        );
        assert_eq!(
            validate_media_url("https://media.example.com:abc/x").unwrap_err(),
            NetPolicyError::InvalidPort
        );
        assert_eq!(
            validate_media_url("https://-bad.example.com/x").unwrap_err(),
            NetPolicyError::InvalidHost
        );
        assert_eq!(
            validate_media_url("https://2001:db8::1/x").unwrap_err(),
            NetPolicyError::InvalidHost
        );
        let long = format!(
            "https://media.example.com/{}",
            "a".repeat(MAX_MEDIA_URL_LENGTH)
        );
        assert_eq!(
            validate_media_url(&long).unwrap_err(),
            NetPolicyError::TooLong
        );
    }

    #[test]
    fn resolves_relative_and_scheme_relative_redirects() {
        let base = validate_media_url("https://media.example.com/a/b.png?x=1").unwrap();

        let relative = resolve_redirect(&base, "c.mp4").unwrap();
        assert_eq!(relative.as_str(), "https://media.example.com/a/c.mp4");

        let absolute_path = resolve_redirect(&base, "/root.png").unwrap();
        assert_eq!(absolute_path.as_str(), "https://media.example.com/root.png");

        let scheme_relative = resolve_redirect(&base, "//cdn.example.org/x.png").unwrap();
        assert_eq!(scheme_relative.as_str(), "https://cdn.example.org/x.png");

        let query_only = resolve_redirect(&base, "?y=2").unwrap();
        assert_eq!(query_only.as_str(), "https://media.example.com/a/b.png?y=2");
    }

    #[test]
    fn redirect_chain_revalidates_every_hop() {
        let chain = validate_redirect_chain(
            "https://media.example.com/x",
            &[
                "/one",
                "https://cdn.example.org/two",
                "//third.example.net/three",
                "/four",
            ],
        )
        .unwrap();
        assert_eq!(chain.len(), 5);
        assert_eq!(chain[4].as_str(), "https://third.example.net/four");

        assert_eq!(
            validate_redirect_chain(
                "https://media.example.com/x",
                &["/1", "/2", "/3", "/4", "/5"]
            )
            .unwrap_err(),
            NetPolicyError::TooManyRedirects
        );
        assert_eq!(
            validate_redirect_chain(
                "https://media.example.com/x",
                &["/ok", "http://evil.example/x"]
            )
            .unwrap_err(),
            NetPolicyError::UnsupportedScheme
        );
        assert_eq!(
            validate_redirect_chain("https://media.example.com/x", &["https://127.0.0.1/admin"])
                .unwrap_err(),
            NetPolicyError::NonPublicHost
        );
    }

    #[test]
    fn bounded_body_rejects_declared_and_streamed_overflow() {
        let body = BoundedBody::new(10);
        assert!(body.declare(Some(10)).is_ok());
        assert_eq!(
            body.declare(Some(11)).unwrap_err(),
            NetPolicyError::ResponseTooLarge
        );

        let mut body = BoundedBody::new(10);
        body.observe(4).unwrap();
        body.observe(6).unwrap();
        assert_eq!(body.seen(), 10);
        assert_eq!(
            body.observe(1).unwrap_err(),
            NetPolicyError::ResponseTooLarge
        );
    }

    #[test]
    fn response_too_large_maps_to_contract_detail() {
        let error = NetPolicyError::ResponseTooLarge.to_desktop_error();
        assert_eq!(error.code(), ErrorCode::ProviderInvalidResponse);
        assert_eq!(error.detail(), Some(ErrorDetail::ResponseTooLarge));
    }
}
