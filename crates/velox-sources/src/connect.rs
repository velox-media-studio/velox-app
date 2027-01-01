use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tokio_util::sync::CancellationToken;
use url::Url;
use velox_mediaserver::ServerKind;
use velox_model::library::{FolderKind, LibraryFolderRule, Source, SourceInput, SourceKind};
use velox_protocol::{
    Auth, FileSystem, HttpClient, HttpConfig, HttpProbe, ProtocolError, WebDavFileSystem,
};
use velox_smb::{SmbAuth, SmbConfig, SmbFileSystem};
use velox_storage::VeloxDatabase;

use crate::address::{ParsedAddress, SourceAddress};
use crate::backend::{smb_auth_for, webdav_auth_for, BuiltFs};
use crate::browse::{open_folder_cursor, FolderCursor, FolderQuery, OpenFolderParams};
use crate::error::{AddressErrorCode, SourceError};
use crate::manager::ManagerInner;
use crate::media_server::{MediaServerFileSystem, ServerProblem, SERVER_ID_OPTION, USER_ID_OPTION};
use crate::options::{LoginMethod, SourceOptions};
use crate::secret::{new_secret_reference, Secret};
use crate::smb_server::SmbServerFileSystem;
use crate::suggest::{FolderSuggestions, ListedFolder};
use crate::summarize::FolderSummarizer;

const CONNECT_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#;

/// A folder selected during the add-source picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSelection {
    pub path: String,
    pub kind: FolderKind,
}

/// Draft connection input. Dropping it leaves no stored state behind.
pub struct Draft {
    pub kind: SourceKind,
    pub address: String,
    pub username: Option<String>,
    pub password: Option<Secret>,
    pub domain: Option<String>,
    pub trusted_cert_fingerprints: Vec<String>,
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Draft")
            .field("kind", &self.kind)
            .field("has_username", &self.username.is_some())
            .field("has_secret", &self.password.is_some())
            .field("has_domain", &self.domain.is_some())
            .finish()
    }
}

impl Draft {
    pub fn new(kind: SourceKind, address: impl Into<String>) -> Self {
        Self {
            kind,
            address: address.into(),
            username: None,
            password: None,
            domain: None,
            trusted_cert_fingerprints: Vec::new(),
        }
    }

    pub fn with_username(mut self, username: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self
    }

    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(Secret::new(password));
        self
    }

    pub fn with_domain(mut self, domain: impl Into<String>) -> Self {
        self.domain = Some(domain.into());
        self
    }

    pub fn with_trusted_fingerprint(mut self, fingerprint: impl Into<String>) -> Self {
        self.trusted_cert_fingerprints
            .push(fingerprint.into().to_ascii_lowercase());
        self
    }
}

/// Result of a successful connection before anything is persisted.
pub struct DraftConnection {
    pub(crate) inner: Arc<ManagerInner>,
    pub(crate) kind: SourceKind,
    pub(crate) canonical: String,
    pub(crate) username: Option<String>,
    pub(crate) secret: Option<Secret>,
    pub(crate) domain: Option<String>,
    pub(crate) login_method: Option<LoginMethod>,
    pub(crate) trusted_fingerprints: Vec<String>,
    pub(crate) built: BuiltFs,
    pub(crate) existing_source_id: Option<u64>,
    pub(crate) parsed: ParsedAddress,
    /// The server connection and the name it calls itself.
    pub(crate) server: Option<(MediaServerFileSystem, String)>,
    /// What `suggest_folders` saw, recorded for search if the source is saved.
    pub(crate) listed: Mutex<Vec<ListedFolder>>,
}

impl fmt::Debug for DraftConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DraftConnection")
            .field("kind", &self.kind)
            .field(
                "has_credentials",
                &(self.username.is_some() || self.secret.is_some()),
            )
            .field("existing", &self.existing_source_id.is_some())
            .finish()
    }
}

impl DraftConnection {
    /// What was found there. A server of the other type is saved as what it is.
    pub fn kind(&self) -> SourceKind {
        self.kind
    }

    pub fn canonical_address(&self) -> &str {
        &self.canonical
    }

    pub fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    pub fn login_method(&self) -> Option<LoginMethod> {
        self.login_method
    }

    /// True when the transport carries no encryption (plain HTTP, or SMB
    /// without negotiated transport encryption knowledge).
    pub fn is_unencrypted(&self) -> bool {
        self.kind != SourceKind::Local && !self.built.encrypted
    }

    pub fn existing_source_id(&self) -> Option<u64> {
        self.existing_source_id
    }

    /// Browses a folder on the un-saved connection without touching the cache.
    pub async fn open_folder(
        &self,
        path: &str,
        query: FolderQuery,
    ) -> Result<FolderCursor, SourceError> {
        let account = self.username.clone();
        let trusted = self.trusted_fingerprints.clone();
        let map_error: crate::browse::ErrorMapper =
            Arc::new(move |error| map_protocol_error(error, &trusted, account.as_deref()));
        open_folder_cursor(OpenFolderParams {
            fs: Arc::clone(&self.built.fs),
            source_id: None,
            cache: None,
            db: Arc::clone(&self.inner.db),
            clock: Arc::clone(&self.inner.clock),
            path: path.to_string(),
            query,
            map_error,
        })
        .await
    }

    /// Convenience single complete listing for the picker.
    pub async fn list_folder(
        &self,
        path: &str,
        query: FolderQuery,
    ) -> Result<crate::browse::FolderSnapshot, SourceError> {
        let mut cursor = self.open_folder(path, query).await?;
        let mut last = None;
        while let Some(item) = cursor.next().await {
            last = Some(item?);
        }
        last.ok_or(SourceError::Other)
    }

    /// Summarizes folder captions for the un-saved connection.
    pub async fn summarize(&self, paths: Vec<String>) -> FolderSummarizer {
        let secret_tag = self
            .secret
            .as_ref()
            .map(|secret| {
                use sha2::{Digest, Sha256};
                let digest = Sha256::digest(secret.expose().as_bytes());
                digest
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            })
            .unwrap_or_default();
        crate::summarize::spawn_summarizer(
            Arc::clone(&self.built.fs),
            Arc::clone(&self.inner.clock),
            format!(
                "draft:{}:{}:{secret_tag}",
                self.canonical,
                self.username.as_deref().unwrap_or("")
            ),
            self.username.clone(),
            self.trusted_fingerprints.clone(),
            Some(Arc::clone(&self.inner.summary_cache)),
            paths,
            true,
            Duration::from_secs(20),
            None,
        )
    }

    /// Name to prefill when saving: the last folder of the address, or the
    /// share or host when the address has no folder. Local addresses are
    /// opaque, so their name comes from the resolved folder.
    pub fn suggested_name(&self) -> Option<String> {
        if let Some((_, name)) = &self.server {
            return Some(name.clone()).filter(|name| !name.trim().is_empty());
        }
        crate::suggest::source_root_name(&self.parsed, self.built.real_path.as_deref())
            .or_else(|| self.parsed.host.clone())
    }

    pub async fn suggest_folders(&self) -> FolderSuggestions {
        if let Some((server, _)) = &self.server {
            return crate::suggest::server_libraries(server).await;
        }
        let is_smb_server = self.kind == SourceKind::Smb && self.parsed.share.is_none();
        let root_name =
            crate::suggest::source_root_name(&self.parsed, self.built.real_path.as_deref());
        let mut found = crate::suggest::suggest_folders_with_options(
            Arc::clone(&self.built.fs),
            is_smb_server,
            Arc::clone(&self.inner.clock),
            self.username.clone(),
            true,
            root_name,
        )
        .await;
        *self
            .listed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = std::mem::take(&mut found.listed);
        found
    }

    /// Persists the source, its secret and folder rules in the safe order.
    pub async fn save(
        &self,
        name: &str,
        check_on_open: bool,
        selections: &[FolderSelection],
    ) -> Result<Source, SourceError> {
        let existing = crate::db_async::find_active_source_by_address(
            Arc::clone(&self.inner.db),
            self.kind,
            self.canonical.clone(),
        )
        .await?;
        if let Some(source) = existing {
            return Err(SourceError::AlreadyExists {
                source_id: source.id,
            });
        }
        let mut extra = serde_json::Map::new();
        if let Some((server, _)) = &self.server {
            if let Some(identity) = server.identity().await {
                if let Some(source_id) = find_same_account(&self.inner, &identity).await? {
                    return Err(SourceError::AlreadyExists { source_id });
                }
                extra.insert(SERVER_ID_OPTION.to_string(), identity.0.into());
                extra.insert(USER_ID_OPTION.to_string(), identity.1.into());
            }
        }
        let options = SourceOptions {
            version: crate::options::SOURCE_OPTIONS_VERSION,
            username: self.username.clone(),
            domain: self.domain.clone(),
            login_method: self.login_method,
            trusted_cert_fingerprints: self.trusted_fingerprints.clone(),
            check_on_open,
            extra,
        }
        .to_json_string();
        let root_selection = selections
            .iter()
            .find(|selection| selection.path.trim().trim_matches('/').is_empty());
        let rules = if let Some(selection) = root_selection {
            vec![LibraryFolderRule {
                path: String::new(),
                included: true,
                kind: selection.kind,
            }]
        } else {
            let mut rules = vec![LibraryFolderRule {
                path: String::new(),
                included: false,
                kind: FolderKind::Auto,
            }];
            for selection in selections {
                let path = selection.path.trim().trim_matches('/').to_string();
                rules.push(LibraryFolderRule {
                    path,
                    included: true,
                    kind: selection.kind,
                });
            }
            rules
        };
        let needs_secret = self.kind != SourceKind::Local
            && !matches!(
                self.login_method,
                Some(LoginMethod::Anonymous)
                    | Some(LoginMethod::Local)
                    | Some(LoginMethod::SmbGuest)
            );
        let persist_secret = needs_secret
            && self
                .secret
                .as_ref()
                .is_some_and(|secret| !secret.is_empty());
        let (credential_ref, pending) = if persist_secret {
            let reference = new_secret_reference();
            let guard = self.inner.secrets.mark_pending(&reference);
            self.inner
                .secrets
                .save(&reference, self.secret.as_ref().expect("secret exists"))
                .await?;
            (Some(reference), Some(guard))
        } else {
            (None, None)
        };
        let input = SourceInput {
            kind: self.kind,
            name: name.to_string(),
            address: self.canonical.clone(),
            options,
            credential_ref: credential_ref.clone(),
        };
        let created = match crate::db_async::create_source_with_library_folders(
            Arc::clone(&self.inner.db),
            input,
            rules,
        )
        .await
        {
            Ok(source) => source,
            Err(error) => {
                if let Some(reference) = &credential_ref {
                    let _ = self.inner.secrets.delete(reference).await;
                }
                drop(pending);
                return Err(error);
            }
        };
        drop(pending);
        if let Some((server, _)) = &self.server {
            server
                .save_session(&self.inner.session_store(created.id))
                .await;
        }
        let listed = std::mem::take(
            &mut *self
                .listed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        record_listed(Arc::clone(&self.inner.db), created.id, listed).await;
        self.inner.record_saved_online(created.clone()).await;
        Ok(created)
    }
}

/// A saved source for the same user of the same server, at any address.
async fn find_same_account(
    inner: &Arc<ManagerInner>,
    (server_id, user_id): &(String, String),
) -> Result<Option<u64>, SourceError> {
    let sources = crate::db_async::list_sources(Arc::clone(&inner.db)).await?;
    let same = |source: &Source| {
        let options = SourceOptions::from_json_str(&source.options);
        let is = |key, wanted: &str| {
            options.extra.get(key).and_then(|value| value.as_str()) == Some(wanted)
        };
        matches!(source.kind, SourceKind::Jellyfin | SourceKind::Emby)
            && is(SERVER_ID_OPTION, server_id)
            && is(USER_ID_OPTION, user_id)
    };
    Ok(sources.into_iter().find(same).map(|source| source.id))
}

/// Lets search find what was listed. A failure only costs the search.
pub(crate) async fn record_listed(
    db: Arc<VeloxDatabase>,
    source_id: u64,
    listed: Vec<ListedFolder>,
) {
    if listed.is_empty() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || {
        for folder in listed {
            let recorded =
                db.record_browsed_folder(source_id, &folder.path, &folder.entries, folder.complete);
            if let Err(error) = recorded {
                tracing::warn!(%error, "listed folder was not recorded for search");
            }
        }
    })
    .await;
}

pub(crate) fn map_protocol_error(
    error: ProtocolError,
    trusted_fingerprints: &[String],
    account: Option<&str>,
) -> SourceError {
    match error {
        ProtocolError::Unauthorized => SourceError::WrongPassword,
        ProtocolError::PermissionDenied(_) => SourceError::PermissionDenied {
            account: account.map(str::to_string),
        },
        ProtocolError::NotFound(_) => SourceError::NotFound,
        ProtocolError::CertificateUntrusted(info) => {
            if !trusted_fingerprints.is_empty()
                && !trusted_fingerprints
                    .iter()
                    .any(|fingerprint| fingerprint.eq_ignore_ascii_case(&info.sha256))
            {
                SourceError::CertificateChanged {
                    expected: trusted_fingerprints.to_vec(),
                    presented: info,
                }
            } else {
                SourceError::CertificateUntrusted(info)
            }
        }
        ProtocolError::ShareListingDenied => SourceError::ShareListingDenied,
        ProtocolError::NotSupportedServer(_) => SourceError::NotAServer,
        ProtocolError::Unsupported(_) | ProtocolError::RangeNotSupported => {
            SourceError::Unsupported
        }
        ProtocolError::InvalidUrl(_) | ProtocolError::InvalidPath(_) => SourceError::Other,
        ProtocolError::TooLarge(_) => SourceError::Unsupported,
        ProtocolError::InvalidResponse(_) => SourceError::NotAServer,
        ProtocolError::Transient(_) => SourceError::TemporarilyUnavailable,
        ProtocolError::Unreachable(_)
        | ProtocolError::Timeout(_)
        | ProtocolError::Interrupted(_) => SourceError::Offline,
        ProtocolError::Io(err) => {
            if matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkDown
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::AddrNotAvailable
            ) {
                SourceError::Offline
            } else if err.kind() == std::io::ErrorKind::NotFound {
                SourceError::NotFound
            } else if err.kind() == std::io::ErrorKind::PermissionDenied {
                SourceError::PermissionDenied {
                    account: account.map(str::to_string),
                }
            } else {
                SourceError::Other
            }
        }
        ProtocolError::SourceChanged | ProtocolError::InvalidRange => SourceError::Other,
        ProtocolError::KeychainLocked => SourceError::KeychainLocked,
        ProtocolError::KeychainUnavailable => SourceError::KeychainUnavailable,
    }
}

fn smb_error_to_source(
    error: ProtocolError,
    account: Option<&str>,
    username: Option<&str>,
) -> SourceError {
    match error {
        ProtocolError::Unauthorized => SourceError::WrongPassword,
        ProtocolError::PermissionDenied(_) => SourceError::PermissionDenied {
            account: account.map(str::to_string),
        },
        ProtocolError::NotFound(_) => SourceError::NotFound,
        ProtocolError::ShareListingDenied => SourceError::ShareListingDenied,
        ProtocolError::NotSupportedServer(_) => SourceError::NotAServer,
        ProtocolError::Unsupported(_) => SourceError::Unsupported,
        ProtocolError::InvalidResponse(_) => SourceError::NotAServer,
        ProtocolError::Transient(_) => SourceError::TemporarilyUnavailable,
        ProtocolError::Unreachable(_)
        | ProtocolError::Timeout(_)
        | ProtocolError::Interrupted(_) => SourceError::Offline,
        ProtocolError::CertificateUntrusted(info) => SourceError::CertificateUntrusted(info),
        other => map_protocol_error(other, &[], username),
    }
}

struct Contacted {
    built: BuiltFs,
    canonical: String,
    login_method: Option<LoginMethod>,
}

struct WebdavProbeOutcome {
    status: u16,
    challenges: Vec<String>,
    final_url: Url,
}

async fn probe_webdav(
    clock: &Arc<dyn crate::clock::Clock>,
    base: &str,
    trusted: &[String],
) -> Result<WebdavProbeOutcome, SourceError> {
    let mut config = HttpConfig::default().with_timeout(Duration::from_secs(10));
    if let Some(fingerprint) = trusted.last() {
        config = config.with_pinned_cert_sha256(fingerprint.clone());
    }
    let client = HttpClient::new_for_url(config, base)
        .map_err(|err| map_protocol_error(err, trusted, None))?;
    let headers = vec![
        ("Depth".to_string(), "0".to_string()),
        (
            "Content-Type".to_string(),
            "application/xml; charset=utf-8".to_string(),
        ),
    ];
    let probe = client.probe(
        "PROPFIND",
        base,
        &headers,
        Some(Bytes::from_static(PROPFIND_BODY.as_bytes())),
    );
    let result = tokio::select! {
        _ = clock.sleep(Duration::from_secs(10)) => {
            return Err(SourceError::Offline);
        }
        result = probe => result,
    };
    match result {
        Ok(HttpProbe {
            final_url,
            status,
            www_authenticate,
        }) => Ok(WebdavProbeOutcome {
            status,
            challenges: www_authenticate,
            final_url,
        }),
        Err(error) => Err(map_protocol_error(error, trusted, None)),
    }
}

fn same_host_redirect_allowed(initial: &Url, final_url: &Url) -> bool {
    if initial.host_str() != final_url.host_str() {
        return false;
    }
    if initial.scheme() == "https" && final_url.scheme() == "http" {
        return false;
    }
    if initial.scheme() == final_url.scheme() {
        return initial.port_or_known_default() == final_url.port_or_known_default();
    }
    initial.scheme() == "http" && final_url.scheme() == "https"
}

fn has_scheme(value: &str, scheme: &str) -> bool {
    value
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|word| word == scheme)
}

fn canonical_webdav_from_url(final_url: &Url) -> Result<String, SourceError> {
    let mut text = final_url.to_string();
    if let Some((before, _)) = text.split_once('?') {
        text = before.to_string();
    }
    if let Some((before, _)) = text.split_once('#') {
        text = before.to_string();
    }
    let parsed = SourceAddress::parse(SourceKind::Webdav, &text)?;
    Ok(parsed.canonical)
}

async fn connect_webdav(
    clock: &Arc<dyn crate::clock::Clock>,
    parsed: &ParsedAddress,
    username: Option<String>,
    secret: Option<Secret>,
    trusted: &[String],
) -> Result<Contacted, SourceError> {
    let candidates: Vec<&str> = if parsed.explicit_scheme {
        vec![parsed.scheme.as_deref().unwrap_or("https")]
    } else {
        vec!["https", "http"]
    };
    let mut last_error = None;
    for (index, scheme) in candidates.iter().enumerate() {
        let base_canonical = parsed.canonical.clone();
        let base = if parsed.explicit_scheme {
            base_canonical
        } else {
            let after = base_canonical
                .split_once("://")
                .map(|(_, rest)| rest)
                .unwrap_or(&base_canonical);
            format!("{scheme}://{after}")
        };
        let probe = match probe_webdav(clock, &base, trusted).await {
            Ok(outcome) => outcome,
            Err(error) => {
                let retry_http = !parsed.explicit_scheme
                    && index == 0
                    && matches!(
                        error,
                        SourceError::Offline | SourceError::Other | SourceError::NotAServer
                    );
                if retry_http {
                    last_error = Some(error);
                    continue;
                }
                return Err(error);
            }
        };
        if probe.status == 401 {
            let has_digest = probe.challenges.iter().any(|h| has_scheme(h, "digest"));
            let has_basic = probe.challenges.iter().any(|h| has_scheme(h, "basic"));
            let method = if has_digest {
                LoginMethod::Digest
            } else if has_basic {
                LoginMethod::Basic
            } else {
                return Err(SourceError::Unsupported);
            };
            let parsed_initial = Url::parse(&base).map_err(|_| SourceError::InvalidAddress {
                code: AddressErrorCode::InvalidSyntax,
            })?;
            let final_url = if same_host_redirect_allowed(&parsed_initial, &probe.final_url) {
                probe.final_url
            } else {
                return Err(SourceError::NotAServer);
            };
            let canonical = canonical_webdav_from_url(&final_url)?;
            let mut config = HttpConfig::default().with_auth(webdav_auth_for(
                Some(method),
                username.as_deref(),
                secret.as_ref(),
            ));
            if let Some(fingerprint) = trusted.last() {
                config = config.with_pinned_cert_sha256(fingerprint.clone());
            }
            let dav = WebDavFileSystem::with_config(&canonical, config)
                .map_err(|err| map_protocol_error(err, trusted, username.as_deref()))?;
            let check = tokio::select! {
                _ = clock.sleep(Duration::from_secs(20)) => return Err(SourceError::Offline),
                result = dav.check() => result,
            };
            match check {
                Ok(()) => {
                    return Ok(Contacted {
                        built: BuiltFs {
                            fs: Arc::new(dav),
                            real_path: None,
                            guard: None,
                            encrypted: canonical.starts_with("https://"),
                            canonical_address: canonical.clone(),
                            login_method: Some(method),
                        },
                        canonical,
                        login_method: Some(method),
                    });
                }
                Err(error) => {
                    let converted = map_protocol_error(error, trusted, username.as_deref());
                    return Err(match converted {
                        SourceError::NotAServer | SourceError::Unsupported => {
                            SourceError::NotAServer
                        }
                        other => other,
                    });
                }
            }
        }
        if probe.status != 207 {
            let error = match probe.status {
                403 => SourceError::PermissionDenied {
                    account: username.clone(),
                },
                404 | 410 => SourceError::NotFound,
                408 | 425 | 429 | 500..=599 => SourceError::TemporarilyUnavailable,
                _ => SourceError::NotAServer,
            };
            // A TLS failure or plain HTTP answer on the first implicit https
            // attempt may mean the server only speaks HTTP.
            let retry_http = !parsed.explicit_scheme
                && index == 0
                && matches!(error, SourceError::NotAServer | SourceError::Offline);
            if retry_http {
                last_error = Some(error);
                continue;
            }
            return Err(error);
        }
        let parsed_initial = Url::parse(&base).map_err(|_| SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidSyntax,
        })?;
        let final_url = if same_host_redirect_allowed(&parsed_initial, &probe.final_url) {
            probe.final_url
        } else {
            return Err(SourceError::NotAServer);
        };
        let canonical = canonical_webdav_from_url(&final_url)?;
        let method = LoginMethod::Anonymous;
        let mut config = HttpConfig::default().with_auth(Auth::None);
        if let Some(fingerprint) = trusted.last() {
            config = config.with_pinned_cert_sha256(fingerprint.clone());
        }
        let dav = WebDavFileSystem::with_config(&canonical, config)
            .map_err(|err| map_protocol_error(err, trusted, username.as_deref()))?;
        let check = tokio::select! {
            _ = clock.sleep(Duration::from_secs(20)) => return Err(SourceError::Offline),
            result = dav.check() => result,
        };
        match check {
            Ok(()) => {
                return Ok(Contacted {
                    built: BuiltFs {
                        fs: Arc::new(dav),
                        real_path: None,
                        guard: None,
                        encrypted: canonical.starts_with("https://"),
                        canonical_address: canonical.clone(),
                        login_method: Some(method),
                    },
                    canonical,
                    login_method: Some(method),
                });
            }
            Err(error) => {
                let converted = map_protocol_error(error, trusted, username.as_deref());
                return Err(match converted {
                    SourceError::NotAServer | SourceError::Unsupported => SourceError::NotAServer,
                    other => other,
                });
            }
        }
    }
    Err(last_error.unwrap_or(SourceError::Offline))
}

async fn connect_smb(
    clock: &Arc<dyn crate::clock::Clock>,
    parsed: &ParsedAddress,
    username: Option<String>,
    secret: Option<Secret>,
    domain: Option<String>,
) -> Result<Contacted, SourceError> {
    let host = parsed.host.clone().ok_or(SourceError::InvalidAddress {
        code: AddressErrorCode::MissingHost,
    })?;
    let port = parsed.port.unwrap_or(445);
    let auth = smb_auth_for(username.as_deref(), secret.as_ref(), domain.as_deref());
    let login_method = if matches!(auth, SmbAuth::Guest) {
        LoginMethod::SmbGuest
    } else {
        LoginMethod::SmbCredentials
    };
    let (fs, result): (Arc<dyn FileSystem>, Result<(), ProtocolError>) = if let Some(share) =
        &parsed.share
    {
        let config = SmbConfig::new(host, share.clone(), auth)
            .with_port(port)
            .with_root(parsed.subpath.join("/"));
        let fs = SmbFileSystem::new(config)
            .map_err(|err| smb_error_to_source(err, username.as_deref(), username.as_deref()))?;
        let check_fs = fs.clone();
        let result = tokio::select! {
            _ = clock.sleep(Duration::from_secs(20)) => return Err(SourceError::Offline),
            result = check_fs.check() => result,
        };
        (Arc::new(fs), result)
    } else {
        let fs = SmbServerFileSystem::new(host, port, auth, Duration::from_secs(10));
        let check_fs = fs.clone();
        let result = tokio::select! {
            _ = clock.sleep(Duration::from_secs(20)) => return Err(SourceError::Offline),
            result = check_fs.check() => result,
        };
        (Arc::new(fs), result)
    };
    match result {
        Ok(()) => Ok(Contacted {
            built: BuiltFs {
                fs,
                real_path: None,
                guard: None,
                encrypted: false,
                canonical_address: parsed.canonical.clone(),
                login_method: Some(login_method),
            },
            canonical: parsed.canonical.clone(),
            login_method: Some(login_method),
        }),
        Err(error) => Err(smb_error_to_source(
            error,
            username.as_deref(),
            username.as_deref(),
        )),
    }
}

/// The address as typed, less any user info, so that a server client can still
/// tell a missing scheme or port from a chosen one.
fn typed_address(raw: &str) -> String {
    let raw = raw.trim();
    let (scheme, rest) = match raw.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), raw),
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}{authority}{path}")
}

async fn connect_work(
    inner: &Arc<ManagerInner>,
    draft: Draft,
    expected_server_id: Option<String>,
) -> Result<DraftConnection, SourceError> {
    let mut kind = draft.kind;
    let typed = typed_address(&draft.address);
    let parsed = SourceAddress::parse(kind, &draft.address)?;
    let draft_username = draft
        .username
        .as_ref()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let draft_secret = draft.password.filter(|secret| !secret.is_empty());
    let username = match draft_username {
        Some(value) => Some(value),
        None => parsed.username.clone(),
    };
    let secret = match draft_secret {
        Some(value) => Some(value),
        None => parsed.password.clone(),
    };
    let domain = draft
        .domain
        .as_ref()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| parsed.domain.clone());
    let trusted: Vec<String> = draft
        .trusted_cert_fingerprints
        .iter()
        .map(|fp| fp.to_ascii_lowercase())
        .collect();
    let mut server = None;
    let (built, canonical, login_method) = match kind {
        SourceKind::Local => {
            let root = inner.local_roots.resolve(&parsed.canonical)?;
            let check = tokio::select! {
                _ = inner.clock.sleep(Duration::from_secs(20)) => return Err(SourceError::Offline),
                result = root.fs.check() => result,
            };
            match check {
                Ok(()) => (
                    BuiltFs {
                        fs: root.fs,
                        real_path: root.real_path,
                        guard: root.guard,
                        encrypted: false,
                        canonical_address: parsed.canonical.clone(),
                        login_method: Some(LoginMethod::Local),
                    },
                    parsed.canonical.clone(),
                    Some(LoginMethod::Local),
                ),
                Err(error) => {
                    let converted = map_protocol_error(error, &[], None);
                    return Err(match converted {
                        SourceError::NotFound => SourceError::Offline,
                        other => other,
                    });
                }
            }
        }
        SourceKind::Webdav => {
            let contacted = connect_webdav(
                &inner.clock,
                &parsed,
                username.clone(),
                secret.clone(),
                &trusted,
            )
            .await?;
            (contacted.built, contacted.canonical, contacted.login_method)
        }
        SourceKind::Smb => {
            let contacted = connect_smb(
                &inner.clock,
                &parsed,
                username.clone(),
                secret.clone(),
                domain.clone(),
            )
            .await?;
            (contacted.built, contacted.canonical, contacted.login_method)
        }
        SourceKind::Jellyfin | SourceKind::Emby => {
            let mut spec = inner
                .server_spec(
                    kind,
                    parsed.canonical.clone(),
                    username.clone().unwrap_or_default(),
                    secret.clone().unwrap_or_else(|| Secret::new("")),
                    trusted.clone(),
                    None,
                )
                .await?;
            spec.server_id = expected_server_id;
            let (fs, info) = MediaServerFileSystem::connect(spec, &typed).await?;
            kind = match info.kind {
                ServerKind::Emby => SourceKind::Emby,
                _ => SourceKind::Jellyfin,
            };
            let canonical = info.base_url.clone();
            let built = BuiltFs {
                fs: Arc::new(fs.clone()),
                real_path: None,
                guard: None,
                encrypted: canonical.starts_with("https://"),
                canonical_address: canonical.clone(),
                login_method: Some(LoginMethod::ServerPassword),
            };
            server = Some((fs, info.name.clone()));
            (built, canonical, Some(LoginMethod::ServerPassword))
        }
        _ => return Err(SourceError::Unsupported),
    };
    let existing = crate::db_async::find_active_source_by_address(
        Arc::clone(&inner.db),
        kind,
        canonical.clone(),
    )
    .await?;
    let mut existing = existing.map(|source| source.id);
    if let (None, Some((server, _))) = (existing, &server) {
        if let Some(identity) = server.identity().await {
            existing = find_same_account(inner, &identity).await?;
        }
    }
    let canonical = built.canonical_address.clone();
    // Re-parse canonical to know whether this is a whole-server SMB source.
    let parsed = SourceAddress::parse(kind, &canonical)?;
    Ok(DraftConnection {
        inner: Arc::clone(inner),
        kind,
        canonical,
        username,
        secret,
        domain,
        login_method,
        trusted_fingerprints: trusted,
        built,
        existing_source_id: existing,
        parsed,
        server,
        listed: Mutex::new(Vec::new()),
    })
}

impl crate::manager::SourceManager {
    /// Connects using the built-in backend stack.
    pub async fn connect(&self, draft: Draft) -> Result<DraftConnection, SourceError> {
        self.connect_with_cancel(draft, CancellationToken::new())
            .await
    }

    /// Connects with cancellation. Dropping the future or cancelling the token
    /// stops promptly and leaves no stored state behind.
    pub async fn connect_with_cancel(
        &self,
        draft: Draft,
        cancel: CancellationToken,
    ) -> Result<DraftConnection, SourceError> {
        self.connect_expecting(draft, None, cancel).await
    }

    /// Connects only if the server there is still the one with this id.
    pub(crate) async fn connect_expecting(
        &self,
        draft: Draft,
        expected_server_id: Option<String>,
        cancel: CancellationToken,
    ) -> Result<DraftConnection, SourceError> {
        let is_server = matches!(draft.kind, SourceKind::Jellyfin | SourceKind::Emby);
        let work = connect_work(&self.inner, draft, expected_server_id);
        let clock = Arc::clone(&self.inner.clock);
        let total = async {
            tokio::select! {
                _ = clock.sleep(CONNECT_TOTAL_TIMEOUT) => Err(if is_server {
                    SourceError::Server(ServerProblem::TimedOut)
                } else {
                    SourceError::Offline
                }),
                result = work => result,
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => Err(SourceError::Cancelled),
            result = total => result,
        }
    }
}
