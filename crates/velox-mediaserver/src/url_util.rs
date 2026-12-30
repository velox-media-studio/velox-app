//! Address parsing, URL joining with reverse-proxy sub-paths, and token stripping.

use crate::error::MediaServerError;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::Url;

/// Probe plan derived from a user-supplied server address.
#[derive(Debug, Clone)]
pub(crate) struct AddressPlan {
    pub(crate) candidates: Vec<Url>,
    pub(crate) original_host: String,
    pub(crate) original_port: Option<u16>,
    pub(crate) is_local: bool,
    /// Explicit input scheme (`Some("http")` / `Some("https")`), or `None` if omitted.
    pub(crate) input_scheme: Option<String>,
}

/// Builds ordered probe candidates from a user-supplied server address.
///
/// Rules:
/// - Missing scheme: try `https` before `http`.
/// - Missing port: try `8096`.
/// - Explicit scheme without port: try the scheme default port before `8096`.
/// - Explicit ports (including default ports like `:443`) are preserved and do not
///   trigger a `8096` fallback.
/// - Unbracketed IPv6 literals are accepted.
/// - Sub-paths and trailing slashes are preserved.
pub(crate) fn address_plan(input: &str) -> Result<AddressPlan, MediaServerError> {
    let trimmed = input.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(MediaServerError::InvalidAddress);
    }

    let (explicit_scheme, rest) = match trimmed.find("://") {
        Some(index) => {
            let scheme = trimmed[..index].to_ascii_lowercase();
            if scheme != "http" && scheme != "https" {
                return Err(MediaServerError::InvalidAddress);
            }
            (Some(scheme), &trimmed[index + 3..])
        }
        None => (None, trimmed),
    };
    if rest.is_empty() || rest.contains('?') || rest.contains('#') || rest.contains('@') {
        return Err(MediaServerError::InvalidAddress);
    }

    let (authority, path_raw) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(MediaServerError::InvalidAddress);
    }
    let path = path_raw.trim_end_matches('/').to_string();

    let host: String;
    let host_url: String;
    let mut explicit_port: Option<u16> = None;

    if authority.starts_with('[') {
        let Some(close) = authority.find(']') else {
            return Err(MediaServerError::InvalidAddress);
        };
        let inner = &authority[1..close];
        inner
            .parse::<Ipv6Addr>()
            .map_err(|_| MediaServerError::InvalidAddress)?;
        let after = &authority[close + 1..];
        if !after.is_empty() {
            let Some(port_text) = after.strip_prefix(':') else {
                return Err(MediaServerError::InvalidAddress);
            };
            explicit_port = Some(parse_explicit_port(port_text)?);
        }
        host = inner.to_string();
        host_url = format!("[{inner}]");
    } else {
        let colon_count = authority.matches(':').count();
        if colon_count >= 2 {
            authority
                .parse::<Ipv6Addr>()
                .map_err(|_| MediaServerError::InvalidAddress)?;
            host = authority.to_string();
            host_url = format!("[{authority}]");
        } else if colon_count == 1 {
            let Some((host_part, port_text)) = authority.split_once(':') else {
                return Err(MediaServerError::InvalidAddress);
            };
            if host_part.is_empty() {
                return Err(MediaServerError::InvalidAddress);
            }
            explicit_port = Some(parse_explicit_port(port_text)?);
            host = host_part.to_string();
            host_url = host_part.to_string();
        } else {
            host = authority.to_string();
            host_url = authority.to_string();
        }
    }
    if host.is_empty() || host_url.is_empty() {
        return Err(MediaServerError::InvalidAddress);
    }

    let make_candidate = |scheme: &str, port: Option<u16>| -> Result<Url, MediaServerError> {
        let mut text = format!("{scheme}://{host_url}");
        if let Some(port) = port {
            text.push_str(&format!(":{port}"));
        }
        if path.is_empty() {
            text.push('/');
        } else {
            text.push_str(&path);
        }
        Url::parse(&text).map_err(|_| MediaServerError::InvalidAddress)
    };

    let mut candidates = Vec::new();
    if let Some(scheme) = &explicit_scheme {
        if let Some(port) = explicit_port {
            candidates.push(make_candidate(scheme, Some(port))?);
        } else {
            candidates.push(make_candidate(scheme, None)?);
            candidates.push(make_candidate(scheme, Some(8096))?);
        }
    } else if let Some(port) = explicit_port {
        candidates.push(make_candidate("https", Some(port))?);
        candidates.push(make_candidate("http", Some(port))?);
    } else {
        candidates.push(make_candidate("https", Some(8096))?);
        candidates.push(make_candidate("https", None)?);
        candidates.push(make_candidate("http", Some(8096))?);
        candidates.push(make_candidate("http", None)?);
    }

    let mut deduped: Vec<Url> = Vec::new();
    for candidate in candidates {
        if !deduped.iter().any(|existing| existing == &candidate) {
            deduped.push(candidate);
        }
    }
    let is_local = is_local_address_host(&host);
    Ok(AddressPlan {
        candidates: deduped,
        original_host: host,
        original_port: explicit_port,
        is_local,
        input_scheme: explicit_scheme,
    })
}

fn parse_explicit_port(port_text: &str) -> Result<u16, MediaServerError> {
    if port_text.is_empty()
        || !port_text
            .chars()
            .all(|character| character.is_ascii_digit())
    {
        return Err(MediaServerError::InvalidAddress);
    }
    let port = port_text
        .parse::<u16>()
        .map_err(|_| MediaServerError::InvalidAddress)?;
    if port == 0 {
        return Err(MediaServerError::InvalidAddress);
    }
    Ok(port)
}

pub(crate) fn normalized_host(host: &str) -> String {
    host.trim()
        .trim_matches(|character| character == '[' || character == ']')
        .to_ascii_lowercase()
}

#[cfg(test)]
pub(crate) fn probe_candidates(input: &str) -> Result<Vec<Url>, MediaServerError> {
    Ok(address_plan(input)?.candidates)
}

/// Returns whether a host string is in the local/private address set.
pub(crate) fn is_local_address_host(host: &str) -> bool {
    let normalized = host
        .trim()
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    if let Ok(ip) = normalized.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => is_local_ipv4(v4),
            IpAddr::V6(v6) => is_local_ipv6(v6),
        };
    }
    if !normalized.contains('.') {
        return true;
    }
    [".local", ".lan", ".home", ".home.arpa", ".internal"]
        .iter()
        .any(|suffix| normalized.ends_with(suffix))
}

fn is_local_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
        || (octets[0] == 169 && octets[1] == 254)
        || octets[0] == 127
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
}

fn is_local_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_local_ipv4(v4);
    }
    if ip.is_loopback() {
        return true;
    }
    let first = ip.segments()[0];
    (first & 0xFE00) == 0xFC00 || (first & 0xFFC0) == 0xFE80
}

/// Returns a normalized server base string without a trailing slash.
pub(crate) fn normalized_base_string(url: &Url) -> String {
    let text = url.as_str();
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() {
        text.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Joins an endpoint path to the server base URL while preserving any reverse-proxy
/// sub-path. Absolute `http(s)` inputs are returned unchanged.
pub(crate) fn join_base_path(base: &Url, path: &str) -> Result<Url, MediaServerError> {
    if path.starts_with("http://") || path.starts_with("https://") {
        return Url::parse(path).map_err(|_| MediaServerError::InvalidAddress);
    }
    let base_path = base.path().trim_end_matches('/');
    let suffix = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let combined = if base_path.is_empty() {
        suffix
    } else {
        format!("{base_path}{suffix}")
    };
    let mut out = base.clone();
    out.set_path(&combined);
    out.set_query(None);
    out.set_fragment(None);
    Ok(out)
}

fn join_server_returned_path(base: &Url, path: &str) -> Result<Url, MediaServerError> {
    let base_path = base.path().trim_end_matches('/');
    let suffix = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let combined = if base_path.is_empty()
        || suffix == base_path
        || suffix.starts_with(&format!("{base_path}/"))
    {
        suffix
    } else {
        format!("{base_path}{suffix}")
    };
    let mut out = base.clone();
    out.set_path(&combined);
    out.set_query(None);
    out.set_fragment(None);
    Ok(out)
}

/// Builds an endpoint URL with encoded query pairs.
pub(crate) fn endpoint_url(
    base: &Url,
    path: &str,
    query: &[(String, String)],
) -> Result<Url, MediaServerError> {
    let mut url = join_base_path(base, path)?;
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
    }
    Ok(url)
}

/// A server-provided URL resolved against the server base.
pub(crate) struct ResolvedServerUrl {
    pub(crate) url: Url,
    pub(crate) same_origin: bool,
    pub(crate) raw_absolute: Option<String>,
}

/// Resolves a server-provided relative URL (for example a transcode playlist path)
/// against the server base while preserving the reverse-proxy sub-path.
///
/// Absolute URLs keep their original string and report whether they share the
/// server's scheme/host/port.
pub(crate) fn resolve_server_url(
    base: &Url,
    raw: &str,
) -> Result<ResolvedServerUrl, MediaServerError> {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let parsed = Url::parse(raw).map_err(|_| MediaServerError::InvalidAddress)?;
        let same_origin = same_origin(base, &parsed);
        return Ok(ResolvedServerUrl {
            url: parsed,
            same_origin,
            raw_absolute: Some(raw.to_string()),
        });
    }
    let without_fragment = match raw.split('#').next() {
        Some(value) => value,
        None => raw,
    };
    let (path, query) = match without_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (without_fragment, None),
    };
    let mut url = join_server_returned_path(base, path)?;
    if let Some(query) = query {
        let parsed: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        if !parsed.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in parsed {
                pairs.append_pair(&key, &value);
            }
        }
    }
    Ok(ResolvedServerUrl {
        url,
        same_origin: true,
        raw_absolute: None,
    })
}

/// Returns whether the final URL is a different server address than the requested one.
///
/// The host must match (case-insensitively and ignoring IPv6 brackets). A same-scheme
/// address change with a different effective port counts as changed. With an explicit
/// scheme, the only tolerated scheme change is a same-host upgrade from `http` on port
/// 80 (or the implicit default) to `https` on port 443 (or the implicit default).
/// Downgrades from `https` to `http` and upgrades on non-default ports count as changed.
/// When the original input omitted its scheme, only an explicitly requested port is
/// compared.
pub(crate) fn address_changed(
    original_scheme: Option<&str>,
    original_host: &str,
    original_port: Option<u16>,
    final_url: &Url,
) -> bool {
    if normalized_host(original_host) != normalized_host(final_url.host_str().unwrap_or("")) {
        return true;
    }
    let Some(original_scheme) = original_scheme else {
        return match original_port {
            Some(port) => final_url.port_or_known_default() != Some(port),
            None => false,
        };
    };
    let original_scheme = original_scheme.to_ascii_lowercase();
    let final_scheme = final_url.scheme().to_ascii_lowercase();
    let original_port = original_port.or_else(|| default_port(&original_scheme));
    let final_port = final_url.port_or_known_default();
    if original_scheme == final_scheme {
        return original_port != final_port;
    }
    !(original_scheme == "http"
        && final_scheme == "https"
        && original_port == Some(80)
        && final_port == Some(443))
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

/// Returns whether two URLs have the same scheme, host, and effective port.
pub(crate) fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme().eq_ignore_ascii_case(right.scheme())
        && left
            .host_str()
            .zip(right.host_str())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        && left.port_or_known_default() == right.port_or_known_default()
}

/// Percent-encodes one path segment and rejects empty, `.` and `..` segments.
pub(crate) fn encode_path_segment(segment: &str) -> Result<String, MediaServerError> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(MediaServerError::InvalidIdentifier);
    }
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    Ok(out)
}

/// Removes token-bearing query parameters (`ApiKey`, `api_key`, `token`, ...).
/// Returns `true` if at least one parameter was removed.
pub(crate) fn strip_token_query(url: &mut Url) -> bool {
    let original: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let original_len = original.len();
    let kept: Vec<(String, String)> = original
        .into_iter()
        .filter(|(key, _)| !is_token_key(key))
        .collect();
    let removed = kept.len() != original_len;
    if removed {
        url.set_query(None);
        if !kept.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in kept {
                pairs.append_pair(&key, &value);
            }
        }
    }
    removed
}

/// Returns whether a query parameter name is token-bearing.
pub(crate) fn is_token_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "api_key" | "apikey" | "api-key" | "token" | "x-emby-token" | "x_emby_token"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate_strings(input: &str) -> Vec<String> {
        probe_candidates(input)
            .expect("candidates")
            .into_iter()
            .map(|url| url.to_string())
            .collect()
    }

    #[test]
    fn missing_scheme_and_port_tries_https_then_http_on_8096() {
        let candidates = candidate_strings("example.invalid");
        assert_eq!(
            candidates,
            vec![
                "https://example.invalid:8096/",
                "https://example.invalid/",
                "http://example.invalid:8096/",
                "http://example.invalid/"
            ]
        );
    }

    #[test]
    fn explicit_scheme_without_port_tries_default_then_8096_and_keeps_subpath() {
        let candidates = candidate_strings("https://example.invalid/proxy/stable/");
        assert_eq!(
            candidates,
            vec![
                "https://example.invalid/proxy/stable",
                "https://example.invalid:8096/proxy/stable"
            ]
        );
    }

    #[test]
    fn explicit_port_keeps_single_path_and_implicit_scheme_tries_https_first() {
        let candidates = candidate_strings("http://example.invalid:9000/a/b/");
        assert_eq!(candidates, vec!["http://example.invalid:9000/a/b"]);
        let implicit = candidate_strings("example.invalid:9000/a");
        assert_eq!(
            implicit,
            vec![
                "https://example.invalid:9000/a",
                "http://example.invalid:9000/a"
            ]
        );
    }

    #[test]
    fn invalid_addresses_are_rejected() {
        for input in [
            "",
            "   ",
            "ftp://example.invalid",
            "http://user:secret@example.invalid",
            "https://example.invalid/a?x=1",
            "http://example.invalid/#frag",
        ] {
            assert_eq!(
                probe_candidates(input).err(),
                Some(MediaServerError::InvalidAddress),
                "input: {input}"
            );
        }
    }

    #[test]
    fn local_address_rules_cover_private_ranges_and_names() {
        for host in [
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.10",
            "169.254.2.3",
            "127.0.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "fc00::1",
            "fd12::3",
            "fe80::1",
            "::1",
            "nas",
            "media.local",
            "media.lan",
            "media.home",
            "media.home.arpa",
            "media.internal",
        ] {
            assert!(is_local_address_host(host), "should be local: {host}");
        }
        for host in ["8.8.8.8", "2001:db8::1", "media.example.com"] {
            assert!(!is_local_address_host(host), "should be public: {host}");
        }
    }

    #[test]
    fn server_urls_keep_reverse_proxy_subpath_and_strip_tokens() {
        let base = Url::parse("https://example.invalid/stable").expect("base");
        let resolved = resolve_server_url(
            &base,
            "/videos/id/master.m3u8?PlaySessionId=ps-1&Tag=v1&ApiKey=fake-key",
        )
        .expect("resolve");
        assert!(resolved.same_origin);
        assert_eq!(resolved.url.path(), "/stable/videos/id/master.m3u8");
        let mut url = resolved.url;
        assert!(strip_token_query(&mut url));
        let query: Vec<(String, String)> = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        assert_eq!(
            query,
            vec![
                ("PlaySessionId".to_string(), "ps-1".to_string()),
                ("Tag".to_string(), "v1".to_string())
            ]
        );
    }

    #[test]
    fn absolute_foreign_urls_are_preserved_and_flagged() {
        let base = Url::parse("https://example.invalid/stable").expect("base");
        let raw = concat!("https://cdn.example.invalid/sub?api_key=", "fake-key");
        let resolved = resolve_server_url(&base, raw).expect("resolve");
        assert!(!resolved.same_origin);
        assert_eq!(resolved.raw_absolute.as_deref(), Some(raw));
        assert_eq!(resolved.url.as_str(), raw);
    }

    #[test]
    fn explicit_default_port_is_not_treated_as_missing() {
        let plan = address_plan("https://example.invalid:443/path").expect("plan");
        let urls: Vec<String> = plan.candidates.iter().map(|url| url.to_string()).collect();
        assert_eq!(urls, vec!["https://example.invalid/path"]);
        assert_eq!(plan.original_port, Some(443));

        let http_plan = address_plan("http://example.invalid:80").expect("http plan");
        let http_urls: Vec<String> = http_plan
            .candidates
            .iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(http_urls, vec!["http://example.invalid/"]);
    }

    #[test]
    fn unbracketed_ipv6_addresses_are_recognized() {
        let plan = address_plan("2001:db8::1").expect("ipv6 plan");
        let urls: Vec<String> = plan.candidates.iter().map(|url| url.to_string()).collect();
        assert_eq!(
            urls,
            vec![
                "https://[2001:db8::1]:8096/",
                "https://[2001:db8::1]/",
                "http://[2001:db8::1]:8096/",
                "http://[2001:db8::1]/"
            ]
        );
        assert!(!plan.is_local);

        let loopback = address_plan("::1").expect("loopback");
        assert!(loopback.is_local);
        assert_eq!(loopback.candidates[0].host_str(), Some("[::1]"));
        let with_scheme = address_plan("http://::1").expect("scheme ipv6");
        assert_eq!(with_scheme.candidates[0].to_string(), "http://[::1]/");
    }

    #[test]
    fn proxy_subpath_deduplication_only_applies_to_server_returned_paths() {
        let base = Url::parse("http://example.invalid/Videos").expect("base");
        let own = join_base_path(&base, "/Videos/item/stream").expect("own");
        assert_eq!(own.path(), "/Videos/Videos/item/stream");
        let served = resolve_server_url(&base, "/Videos/item/master.m3u8?Tag=1").expect("served");
        assert_eq!(served.url.path(), "/Videos/item/master.m3u8");
        let served_other = resolve_server_url(&base, "/other/master.m3u8").expect("served other");
        assert_eq!(served_other.url.path(), "/Videos/other/master.m3u8");
    }

    #[test]
    fn path_segment_encoding_rejects_dots_and_preserves_underscores() {
        assert_eq!(encode_path_segment("ver_2").expect("underscore"), "ver_2");
        assert_eq!(encode_path_segment("a b/c").expect("encoded"), "a%20b%2Fc");
        for invalid in ["", ".", ".."] {
            assert_eq!(
                encode_path_segment(invalid).err(),
                Some(MediaServerError::InvalidIdentifier)
            );
        }
    }

    #[test]
    fn address_changed_matches_same_address_and_default_upgrade() {
        let unchanged: &[(Option<&str>, &str, Option<u16>, &str)] = &[
            (None, "example.invalid", None, "http://example.invalid/"),
            (None, "example.invalid", None, "https://example.invalid/"),
            (
                None,
                "example.invalid",
                Some(8096),
                "http://example.invalid:8096/x",
            ),
            (
                Some("http"),
                "example.invalid",
                None,
                "http://example.invalid/x",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(80),
                "http://example.invalid:80/x",
            ),
            (
                Some("https"),
                "example.invalid",
                None,
                "https://example.invalid/x",
            ),
            (
                Some("https"),
                "example.invalid",
                Some(443),
                "https://example.invalid:443/",
            ),
            (
                Some("https"),
                "example.invalid",
                Some(8443),
                "https://example.invalid:8443/",
            ),
            (
                Some("https"),
                "EXAMPLE.invalid",
                None,
                "https://example.invalid/",
            ),
            // Same-host default HTTP to HTTPS upgrades, implicit or explicit 80 -> 443.
            (
                Some("http"),
                "example.invalid",
                None,
                "https://example.invalid/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(80),
                "https://example.invalid/",
            ),
            (
                Some("http"),
                "example.invalid",
                None,
                "https://example.invalid:443/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(80),
                "https://example.invalid:443/",
            ),
            (Some("http"), "[::1]", None, "https://[::1]/"),
        ];
        for (scheme, host, port, final_url) in unchanged {
            let final_url = Url::parse(final_url).expect("final url");
            assert!(
                !address_changed(*scheme, host, *port, &final_url),
                "should be unchanged: scheme={scheme:?} host={host} port={port:?} final={final_url}"
            );
        }
    }

    #[test]
    fn address_changed_rejects_other_hosts_ports_schemes_and_nondefault_upgrades() {
        let changed: &[(Option<&str>, &str, Option<u16>, &str)] = &[
            // Different host or subdomain.
            (
                Some("https"),
                "example.invalid",
                None,
                "https://other.invalid/",
            ),
            (
                Some("https"),
                "example.invalid",
                None,
                "https://sub.example.invalid/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(80),
                "http://other.invalid/",
            ),
            // Same host, same scheme, different port.
            (
                Some("http"),
                "example.invalid",
                Some(80),
                "http://example.invalid:8080/",
            ),
            (
                Some("http"),
                "example.invalid",
                None,
                "http://example.invalid:8096/",
            ),
            (
                Some("https"),
                "example.invalid",
                None,
                "https://example.invalid:8443/",
            ),
            (
                Some("https"),
                "example.invalid",
                Some(443),
                "https://example.invalid:8443/",
            ),
            (
                None,
                "example.invalid",
                Some(8096),
                "http://example.invalid:8097/",
            ),
            (
                None,
                "example.invalid",
                Some(8096),
                "https://example.invalid:8097/",
            ),
            // HTTPS to HTTP downgrade is never allowed.
            (
                Some("https"),
                "example.invalid",
                None,
                "http://example.invalid/",
            ),
            (
                Some("https"),
                "example.invalid",
                Some(443),
                "http://example.invalid:80/",
            ),
            (
                Some("https"),
                "example.invalid",
                Some(8443),
                "http://example.invalid:8443/",
            ),
            // HTTP to HTTPS only on default 80 -> 443.
            (
                Some("http"),
                "example.invalid",
                None,
                "https://example.invalid:8443/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(8080),
                "https://example.invalid/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(8080),
                "https://example.invalid:8080/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(8096),
                "https://example.invalid:8443/",
            ),
            (
                Some("http"),
                "example.invalid",
                Some(80),
                "https://example.invalid:8443/",
            ),
        ];
        for (scheme, host, port, final_url) in changed {
            let final_url = Url::parse(final_url).expect("final url");
            assert!(
                address_changed(*scheme, host, *port, &final_url),
                "should be changed: scheme={scheme:?} host={host} port={port:?} final={final_url}"
            );
        }
    }
}
