use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use url::{Host, Url};
use velox_model::library::SourceKind;

use crate::error::{AddressErrorCode, SourceError};
use crate::secret::Secret;

const PATH_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'*')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

fn encode_segment(segment: &str) -> String {
    utf8_percent_encode(segment, PATH_SET).to_string()
}

fn decode_segment(segment: &str) -> Result<String, SourceError> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidPath,
        });
    }
    let decoded =
        percent_decode_str(segment)
            .decode_utf8()
            .map_err(|_| SourceError::InvalidAddress {
                code: AddressErrorCode::InvalidPath,
            })?;
    if decoded.is_empty()
        || decoded == "."
        || decoded == ".."
        || decoded.contains('/')
        || decoded.contains('\\')
        || decoded.contains('\0')
        || decoded.chars().any(|ch| ch.is_control())
    {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidPath,
        });
    }
    Ok(decoded.into_owned())
}

fn decode_userinfo(value: &str) -> Result<String, SourceError> {
    percent_decode_str(value)
        .decode_utf8()
        .map(|value| value.into_owned())
        .map_err(|_| SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidCredentials,
        })
}

fn format_url_host(host: Host<&str>) -> Result<String, SourceError> {
    match host {
        Host::Domain(domain) => {
            let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
            if domain.is_empty() {
                return Err(SourceError::InvalidAddress {
                    code: AddressErrorCode::MissingHost,
                });
            }
            Ok(domain)
        }
        Host::Ipv4(addr) => Ok(addr.to_string()),
        Host::Ipv6(addr) => Ok(format!("[{addr}]")),
    }
}

fn parse_scheme_and_path(raw: &str) -> Result<Vec<String>, SourceError> {
    let raw = raw.strip_prefix('/').unwrap_or(raw);
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let raw = raw.trim_end_matches('/');
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut segments = Vec::new();
    for part in raw.split('/') {
        segments.push(decode_segment(part)?);
    }
    Ok(segments)
}

#[allow(clippy::type_complexity)]
fn parse_authority_host_port(
    authority: &str,
) -> Result<(String, Option<u16>, Option<(String, Option<Secret>)>), SourceError> {
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, rest)) => (Some(userinfo), rest),
        None => (None, authority),
    };
    let credentials = match userinfo {
        Some(info) => {
            if info.is_empty() {
                None
            } else {
                let (username, password) = match info.split_once(':') {
                    Some((u, p)) => (u, Some(p)),
                    None => (info, None),
                };
                let username = decode_userinfo(username)?;
                let password = match password {
                    Some(p) => Some(Secret::new(decode_userinfo(p)?)),
                    None => None,
                };
                if username.is_empty() && password.is_none() {
                    None
                } else {
                    Some((username, password))
                }
            }
        }
        None => None,
    };
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (inside, after) = rest.split_once(']').ok_or(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidSyntax,
        })?;
        let addr: Ipv6Addr = inside.parse().map_err(|_| SourceError::InvalidAddress {
            code: AddressErrorCode::MissingHost,
        })?;
        let port = if after.is_empty() {
            None
        } else if let Some(port_text) = after.strip_prefix(':') {
            Some(parse_port(port_text)?)
        } else {
            return Err(SourceError::InvalidAddress {
                code: AddressErrorCode::InvalidSyntax,
            });
        };
        (format!("[{addr}]"), port)
    } else {
        let colons = hostport.matches(':').count();
        if colons == 0 {
            (hostport.to_string(), None)
        } else if colons == 1 {
            let (host, port_text) = hostport.rsplit_once(':').unwrap();
            (host.to_string(), Some(parse_port(port_text)?))
        } else {
            // Unbracketed IPv6 literal.
            let addr: Ipv6Addr = hostport.parse().map_err(|_| SourceError::InvalidAddress {
                code: AddressErrorCode::MissingHost,
            })?;
            (format!("[{addr}]"), None)
        }
    };
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::MissingHost,
        });
    }
    if host.starts_with('[') {
        if let Ok(addr) = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<Ipv6Addr>()
        {
            let normalized = format!("[{addr}]");
            return Ok((normalized, port, credentials));
        }
    } else if let Ok(addr) = host.parse::<Ipv4Addr>() {
        return Ok((addr.to_string(), port, credentials));
    }
    if host.chars().any(|ch| {
        ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '\\' | '@' | '?' | '#')
    }) {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidSyntax,
        });
    }
    Ok((host, port, credentials))
}

fn parse_port(text: &str) -> Result<u16, SourceError> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidPort,
        });
    }
    let port: u32 = text.parse().map_err(|_| SourceError::InvalidAddress {
        code: AddressErrorCode::InvalidPort,
    })?;
    if port == 0 || port > u16::MAX as u32 {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidPort,
        });
    }
    Ok(port as u16)
}

/// Parsed and canonicalized source address plus credentials extracted from
/// the input address itself.
#[derive(Clone)]
pub struct ParsedAddress {
    pub kind: SourceKind,
    pub canonical: String,
    pub username: Option<String>,
    pub domain: Option<String>,
    pub password: Option<Secret>,
    pub explicit_scheme: bool,
    pub scheme: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub share: Option<String>,
    pub subpath: Vec<String>,
}

impl fmt::Debug for ParsedAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedAddress")
            .field("kind", &self.kind)
            .field(
                "has_credentials",
                &(self.username.is_some() || self.password.is_some()),
            )
            .field("explicit_scheme", &self.explicit_scheme)
            .finish()
    }
}

fn parse_smb(input: &str) -> Result<ParsedAddress, SourceError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::Empty,
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("smb://") {
        &trimmed[6..]
    } else if let Some(stripped) = trimmed.strip_prefix("\\\\") {
        let converted = stripped.replace('\\', "/");
        return parse_smb_authority_and_path(&converted);
    } else if let Some(stripped) = trimmed.strip_prefix("//") {
        stripped
    } else if trimmed.contains("://") {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidScheme,
        });
    } else {
        trimmed
    };
    parse_smb_authority_and_path(rest)
}

fn parse_smb_authority_and_path(input: &str) -> Result<ParsedAddress, SourceError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::MissingHost,
        });
    }
    if input.contains('?') || input.contains('#') {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidSyntax,
        });
    }
    let (authority, path) = match input.find('/') {
        Some(index) => (&input[..index], &input[index + 1..]),
        None => (input, ""),
    };
    let (host, port, credentials) = parse_authority_host_port(authority)?;
    let mut segments = parse_scheme_and_path(path)?;
    if let Some(share) = segments.first_mut() {
        *share = share.to_ascii_lowercase();
    }
    let share = segments.first().cloned();
    let subpath = if segments.len() > 1 {
        segments[1..].to_vec()
    } else {
        Vec::new()
    };
    let mut canonical = format!("smb://{host}");
    if let Some(port) = port {
        if port != 445 {
            canonical.push(':');
            canonical.push_str(&port.to_string());
        }
    }
    if segments.is_empty() {
        canonical.push('/');
    } else {
        for segment in &segments {
            canonical.push('/');
            canonical.push_str(&encode_segment(segment));
        }
    }
    let (username, password) = match credentials {
        Some((username, password)) => (
            if username.is_empty() {
                None
            } else {
                Some(username)
            },
            password,
        ),
        None => (None, None),
    };
    let (domain, username) = match username {
        Some(username) => {
            if let Some((domain, user)) = username.split_once(';') {
                if !domain.trim().is_empty() && !user.trim().is_empty() {
                    (
                        Some(domain.trim().to_string()),
                        Some(user.trim().to_string()),
                    )
                } else {
                    (None, Some(username))
                }
            } else {
                (None, Some(username))
            }
        }
        None => (None, None),
    };
    Ok(ParsedAddress {
        kind: SourceKind::Smb,
        canonical,
        username,
        domain,
        password,
        explicit_scheme: false,
        scheme: Some("smb".into()),
        host: Some(host),
        port,
        share,
        subpath,
    })
}

fn parse_webdav(input: &str) -> Result<ParsedAddress, SourceError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::Empty,
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    let (full, explicit_scheme) = if lower.starts_with("http://") || lower.starts_with("https://") {
        (trimmed.to_string(), true)
    } else if trimmed.contains("://") {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidScheme,
        });
    } else {
        (format!("https://{trimmed}"), false)
    };
    let after_scheme = full.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    if after_scheme.is_empty() || after_scheme.starts_with('/') {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::MissingHost,
        });
    }
    // Reject dot segments before the URL parser normalizes them away.
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let raw_path = &after_scheme[authority_end..];
    let raw_path = raw_path.split(['?', '#']).next().unwrap_or("");
    for part in raw_path.split('/') {
        if part.is_empty() {
            continue;
        }
        let decoded =
            percent_decode_str(part)
                .decode_utf8()
                .map_err(|_| SourceError::InvalidAddress {
                    code: AddressErrorCode::InvalidPath,
                })?;
        if decoded == "." || decoded == ".." {
            return Err(SourceError::InvalidAddress {
                code: AddressErrorCode::InvalidPath,
            });
        }
    }
    let url = Url::parse(&full).map_err(|_| SourceError::InvalidAddress {
        code: AddressErrorCode::InvalidSyntax,
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidScheme,
        });
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidSyntax,
        });
    }
    let host = format_url_host(url.host().ok_or(SourceError::InvalidAddress {
        code: AddressErrorCode::MissingHost,
    })?)?;
    let port = url.port();
    if port == Some(0) {
        return Err(SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidPort,
        });
    }
    let username = decode_userinfo(url.username())?;
    let password = match url.password() {
        Some(raw) => Some(Secret::new(decode_userinfo(raw)?)),
        None => None,
    };
    let username = if username.is_empty() {
        None
    } else {
        Some(username)
    };
    let path = url.path();
    let segments = parse_scheme_and_path(path.trim_start_matches('/'))?;
    let mut canonical = format!("{}://{host}", url.scheme());
    if let Some(port) = port {
        let default =
            (url.scheme() == "http" && port == 80) || (url.scheme() == "https" && port == 443);
        if !default {
            canonical.push(':');
            canonical.push_str(&port.to_string());
        }
    }
    if segments.is_empty() {
        canonical.push('/');
    } else {
        for segment in &segments {
            canonical.push('/');
            canonical.push_str(&encode_segment(segment));
        }
        canonical.push('/');
    }
    Ok(ParsedAddress {
        kind: SourceKind::Webdav,
        canonical,
        username,
        domain: None,
        password,
        explicit_scheme,
        scheme: Some(url.scheme().to_string()),
        host: Some(host),
        port,
        share: None,
        subpath: segments,
    })
}

/// Source address parsing and canonicalization.
pub struct SourceAddress;

impl SourceAddress {
    pub fn parse(kind: SourceKind, input: &str) -> Result<ParsedAddress, SourceError> {
        match kind {
            SourceKind::Local => {
                if input.trim().is_empty() {
                    return Err(SourceError::InvalidAddress {
                        code: AddressErrorCode::Empty,
                    });
                }
                Ok(ParsedAddress {
                    kind: SourceKind::Local,
                    canonical: input.to_string(),
                    username: None,
                    domain: None,
                    password: None,
                    explicit_scheme: false,
                    scheme: None,
                    host: None,
                    port: None,
                    share: None,
                    subpath: Vec::new(),
                })
            }
            SourceKind::Smb => parse_smb(input),
            SourceKind::Webdav => parse_webdav(input),
            SourceKind::Jellyfin | SourceKind::Emby => {
                let mut parsed = parse_webdav(input)?;
                parsed.kind = kind;
                Ok(parsed)
            }
            _ => Err(SourceError::InvalidAddress {
                code: AddressErrorCode::UnsupportedKind,
            }),
        }
    }
}
