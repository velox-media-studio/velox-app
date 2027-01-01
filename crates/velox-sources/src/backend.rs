use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use velox_model::library::SourceKind;
use velox_protocol::{Auth, FileSystem, HttpConfig, LocalFileSystem, WebDavFileSystem};
use velox_smb::{SmbAuth, SmbConfig, SmbFileSystem};

use crate::address::SourceAddress;
use crate::error::SourceError;
use crate::local::{LocalRootGuard, LocalRoots, PathLocalRoots};
use crate::options::LoginMethod;
use crate::secret::Secret;
use crate::smb_server::SmbServerFileSystem;

/// Parameters needed to build one filesystem without touching the network.
pub struct BackendSpec {
    pub kind: SourceKind,
    pub address: String,
    pub username: Option<String>,
    pub secret: Option<Secret>,
    pub domain: Option<String>,
    pub login_method: Option<LoginMethod>,
    pub trusted_cert_fingerprints: Vec<String>,
    pub local_roots: Arc<dyn LocalRoots>,
}

impl fmt::Debug for BackendSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackendSpec")
            .field("kind", &self.kind)
            .field(
                "has_credentials",
                &(self.username.is_some() || self.secret.is_some()),
            )
            .finish()
    }
}

/// Constructed filesystem plus any platform grant it needs kept alive.
pub struct BuiltFs {
    pub fs: Arc<dyn FileSystem>,
    pub real_path: Option<PathBuf>,
    pub guard: Option<LocalRootGuard>,
    pub encrypted: bool,
    pub canonical_address: String,
    pub login_method: Option<LoginMethod>,
}

impl fmt::Debug for BuiltFs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuiltFs")
            .field("encrypted", &self.encrypted)
            .field("has_real_path", &self.real_path.is_some())
            .finish()
    }
}

/// Builds a filesystem from a stored source or draft. Implementations must not
/// perform network I/O here.
pub trait BackendFactory: Send + Sync {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError>;
}

/// Production backend factory for local, WebDAV and SMB sources.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemBackendFactory;

impl SystemBackendFactory {
    pub fn boxed() -> Arc<dyn BackendFactory> {
        Arc::new(Self)
    }
}

pub fn smb_auth_for(
    username: Option<&str>,
    secret: Option<&Secret>,
    domain: Option<&str>,
) -> SmbAuth {
    let username = username.unwrap_or("").trim();
    let password = secret.map(Secret::expose).unwrap_or("");
    if username.is_empty() || (username.eq_ignore_ascii_case("guest") && password.is_empty()) {
        return SmbAuth::Guest;
    }
    let domain = domain
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (username, domain) = match (domain, username.split_once('\\')) {
        (None, Some((domain, user))) if !domain.trim().is_empty() && !user.trim().is_empty() => {
            (user.trim().to_string(), Some(domain.trim().to_string()))
        }
        (domain, _) => (username.to_string(), domain),
    };
    SmbAuth::Credentials {
        username,
        password: password.to_string(),
        domain,
    }
}

pub fn webdav_auth_for(
    method: Option<LoginMethod>,
    username: Option<&str>,
    secret: Option<&Secret>,
) -> Auth {
    let username = username.unwrap_or("");
    let password = secret.map(Secret::expose).unwrap_or("");
    match method {
        Some(LoginMethod::Digest) => Auth::Digest {
            username: username.to_string(),
            password: password.to_string(),
        },
        Some(LoginMethod::Basic) => Auth::Basic {
            username: username.to_string(),
            password: password.to_string(),
        },
        Some(LoginMethod::Anonymous)
        | Some(LoginMethod::Local)
        | Some(LoginMethod::SmbGuest)
        | Some(LoginMethod::SmbCredentials)
        | Some(LoginMethod::ServerPassword) => Auth::None,
        None => {
            if username.is_empty() && password.is_empty() {
                Auth::None
            } else {
                Auth::Basic {
                    username: username.to_string(),
                    password: password.to_string(),
                }
            }
        }
    }
}

impl BackendFactory for SystemBackendFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError> {
        let parsed = SourceAddress::parse(spec.kind, &spec.address)?;
        match spec.kind {
            SourceKind::Local => {
                let root = spec.local_roots.resolve(&parsed.canonical)?;
                Ok(BuiltFs {
                    fs: root.fs,
                    real_path: root.real_path,
                    guard: root.guard,
                    encrypted: false,
                    canonical_address: parsed.canonical,
                    login_method: Some(LoginMethod::Local),
                })
            }
            SourceKind::Webdav => {
                let method = spec.login_method.or_else(|| {
                    if spec.username.is_some() || spec.secret.is_some() {
                        Some(LoginMethod::Basic)
                    } else {
                        Some(LoginMethod::Anonymous)
                    }
                });
                let auth = webdav_auth_for(method, spec.username.as_deref(), spec.secret.as_ref());
                let mut config = HttpConfig::default().with_auth(auth);
                if let Some(fingerprint) = spec.trusted_cert_fingerprints.last() {
                    config = config.with_pinned_cert_sha256(fingerprint.clone());
                }
                let dav = WebDavFileSystem::with_config(&parsed.canonical, config)
                    .map_err(|err| SourceError::Other.map_protocol(err))?;
                let encrypted = parsed.scheme.as_deref() == Some("https");
                Ok(BuiltFs {
                    fs: Arc::new(dav),
                    real_path: None,
                    guard: None,
                    encrypted,
                    canonical_address: parsed.canonical,
                    login_method: method,
                })
            }
            SourceKind::Smb => {
                let host = parsed.host.clone().ok_or(SourceError::InvalidAddress {
                    code: crate::error::AddressErrorCode::MissingHost,
                })?;
                let port = parsed.port.unwrap_or(445);
                let auth = smb_auth_for(
                    spec.username.as_deref(),
                    spec.secret.as_ref(),
                    spec.domain.as_deref(),
                );
                let method = if matches!(auth, SmbAuth::Guest) {
                    LoginMethod::SmbGuest
                } else {
                    LoginMethod::SmbCredentials
                };
                let fs: Arc<dyn FileSystem> = if let Some(share) = &parsed.share {
                    let root = parsed.subpath.join("/");
                    let config = SmbConfig::new(host, share.clone(), auth)
                        .with_port(port)
                        .with_root(root);
                    let smb = SmbFileSystem::new(config)
                        .map_err(|err| SourceError::Other.map_protocol(err))?;
                    Arc::new(smb)
                } else {
                    Arc::new(SmbServerFileSystem::new(
                        host,
                        port,
                        auth,
                        Duration::from_secs(10),
                    ))
                };
                Ok(BuiltFs {
                    fs,
                    real_path: None,
                    guard: None,
                    encrypted: false,
                    canonical_address: parsed.canonical,
                    login_method: Some(method),
                })
            }
            _ => Err(SourceError::Unsupported),
        }
    }
}

/// Helper extension to map protocol errors where no account context is needed.
trait MapProtocol {
    fn map_protocol(self, err: velox_protocol::ProtocolError) -> SourceError;
}

impl MapProtocol for SourceError {
    fn map_protocol(self, err: velox_protocol::ProtocolError) -> SourceError {
        crate::connect::map_protocol_error(err, &[], None)
    }
}

pub fn local_roots_default() -> Arc<dyn LocalRoots> {
    PathLocalRoots::boxed()
}

/// Creates a local filesystem directly for a resolved path (used by tests).
pub fn local_fs(path: impl Into<PathBuf>) -> Arc<dyn FileSystem> {
    Arc::new(LocalFileSystem::new(path))
}
