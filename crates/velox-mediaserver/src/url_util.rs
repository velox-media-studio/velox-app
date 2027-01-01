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
#[path = "url_util_tests.rs"]
mod tests;
