use std::fmt;
use std::time::Duration;

/// Default TCP/negotiate timeout for one SMB operation.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default idle timeout before pooled SMB connections are closed.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Default maximum number of SMB connections kept by one filesystem.
pub const DEFAULT_MAX_CONNECTIONS: usize = 3;

/// Authentication settings for an SMB server.
#[derive(Clone, PartialEq, Eq)]
pub enum SmbAuth {
    /// Guest / anonymous access.
    Guest,
    /// Username and password authentication with optional domain.
    Credentials {
        /// Account name.
        username: String,
        /// Account password. Never shown in Debug output or error messages.
        password: String,
        /// Optional Windows domain or workgroup.
        domain: Option<String>,
    },
}

impl SmbAuth {
    /// Creates credential authentication without a domain.
    pub fn credentials(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self::Credentials {
            username: username.into(),
            password: password.into(),
            domain: None,
        }
    }

    /// Creates credential authentication with a domain.
    pub fn credentials_with_domain(
        username: impl Into<String>,
        password: impl Into<String>,
        domain: impl Into<String>,
    ) -> Self {
        Self::Credentials {
            username: username.into(),
            password: password.into(),
            domain: Some(domain.into()),
        }
    }

    /// Sets the domain on credential authentication.
    pub fn with_domain(self, domain: impl Into<String>) -> Self {
        match self {
            Self::Credentials {
                username, password, ..
            } => Self::Credentials {
                username,
                password,
                domain: Some(domain.into()),
            },
            Self::Guest => Self::Guest,
        }
    }
}

impl fmt::Debug for SmbAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Guest => f.write_str("Guest"),
            Self::Credentials {
                username, domain, ..
            } => f
                .debug_struct("Credentials")
                .field("username", username)
                .field("password", &"<redacted>")
                .field("domain", domain)
                .finish(),
        }
    }
}

pub(crate) fn auth_parts(auth: &SmbAuth) -> (String, String, String) {
    match auth {
        SmbAuth::Guest => ("Guest".into(), String::new(), String::new()),
        SmbAuth::Credentials {
            username,
            password,
            domain,
        } => (
            username.clone(),
            password.clone(),
            domain.clone().unwrap_or_default(),
        ),
    }
}

/// Builds the underlying SMB client configuration from the single place that
/// owns credential handling for this crate.
pub(crate) fn build_client_config(
    addr: String,
    auth: &SmbAuth,
    timeout: Duration,
) -> smb2::ClientConfig {
    let (username, password, domain) = auth_parts(auth);
    smb2::ClientConfig {
        addr,
        username,
        password,
        domain,
        timeout,
        response_timeout: Some(timeout),
        auto_reconnect: false,
        compression: false,
        dfs_enabled: false,
        require_encryption: false,
        ..Default::default()
    }
}

/// Connection settings for an SMB share.
#[derive(Clone, Debug)]
pub struct SmbConfig {
    /// Server hostname or IP address.
    pub host: String,
    /// SMB TCP port (default 445).
    pub port: u16,
    /// Share name.
    pub share: String,
    /// Starting directory inside the share (empty for the share root).
    pub root: String,
    /// Authentication settings.
    pub auth: SmbAuth,
    /// Timeout for one connection or SMB operation.
    pub timeout: Duration,
    /// Maximum number of connections kept by this filesystem.
    pub max_connections: usize,
    /// Idle time after which pooled connections are closed.
    pub idle_timeout: Duration,
}

impl SmbConfig {
    /// Creates a config with defaults for port, root, timeout, connection
    /// count, and idle timeout.
    pub fn new(host: impl Into<String>, share: impl Into<String>, auth: SmbAuth) -> Self {
        Self {
            host: host.into(),
            port: 445,
            share: share.into(),
            root: String::new(),
            auth,
            timeout: DEFAULT_TIMEOUT,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }

    /// Sets the TCP port.
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Sets the starting directory inside the share.
    pub fn with_root(mut self, root: impl Into<String>) -> Self {
        self.root = root.into();
        self
    }

    /// Sets the operation timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the maximum number of connections.
    pub fn with_max_connections(mut self, max_connections: usize) -> Self {
        self.max_connections = max_connections;
        self
    }

    /// Sets the idle connection timeout.
    pub fn with_idle_timeout(mut self, idle_timeout: Duration) -> Self {
        self.idle_timeout = idle_timeout;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_requirements() {
        let config = SmbConfig::new("nas.local", "media", SmbAuth::Guest);
        assert_eq!(config.port, 445);
        assert_eq!(config.timeout, Duration::from_secs(10));
        assert_eq!(config.max_connections, 3);
        assert_eq!(config.root, "");
        assert!(config.idle_timeout > Duration::ZERO);
    }

    #[test]
    fn debug_redacts_password() {
        let secret = "super-secret-pass";
        let auth = SmbAuth::credentials("alice", secret);
        let auth_debug = format!("{auth:?}");
        assert!(!auth_debug.contains(secret));
        assert!(auth_debug.contains("<redacted>"));

        let config = SmbConfig::new("nas.local", "media", auth); // moved auth copy separately
        let _ = config;
        let config = SmbConfig::new(
            "nas.local",
            "media",
            SmbAuth::credentials_with_domain("alice", secret, "WORKGROUP"),
        );
        let config_debug = format!("{config:?}");
        assert!(!config_debug.contains(secret));
        assert!(config_debug.contains("<redacted>"));
        assert!(format!("{:?}", SmbAuth::Guest).contains("Guest"));
    }
}
