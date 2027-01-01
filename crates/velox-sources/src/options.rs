use serde_json::{Map, Value};

pub const SOURCE_OPTIONS_VERSION: u32 = 1;

/// How WebDAV authentication was chosen during connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMethod {
    Anonymous,
    Basic,
    Digest,
    SmbGuest,
    SmbCredentials,
    /// A Jellyfin or Emby account.
    ServerPassword,
    Local,
}

impl LoginMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            LoginMethod::Anonymous => "anonymous",
            LoginMethod::Basic => "basic",
            LoginMethod::Digest => "digest",
            LoginMethod::SmbGuest => "smb_guest",
            LoginMethod::SmbCredentials => "smb_credentials",
            Self::ServerPassword => "server_password",
            LoginMethod::Local => "local",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "anonymous" => Some(LoginMethod::Anonymous),
            "basic" => Some(LoginMethod::Basic),
            "digest" => Some(LoginMethod::Digest),
            "smb_guest" => Some(LoginMethod::SmbGuest),
            "smb_credentials" => Some(LoginMethod::SmbCredentials),
            "server_password" => Some(LoginMethod::ServerPassword),
            "local" => Some(LoginMethod::Local),
            _ => None,
        }
    }
}

/// Non-secret source options persisted in `sources.options`. Unknown keys are
/// preserved when updating.
#[derive(Clone, PartialEq)]
pub struct SourceOptions {
    pub version: u32,
    pub username: Option<String>,
    pub domain: Option<String>,
    pub login_method: Option<LoginMethod>,
    pub trusted_cert_fingerprints: Vec<String>,
    pub check_on_open: bool,
    pub extra: Map<String, Value>,
}

impl std::fmt::Debug for SourceOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceOptions")
            .field("version", &self.version)
            .field("has_username", &self.username.is_some())
            .field("has_domain", &self.domain.is_some())
            .field("login_method", &self.login_method)
            .field("trusted_cert_fingerprints", &self.trusted_cert_fingerprints)
            .field("check_on_open", &self.check_on_open)
            .field("extra_keys", &self.extra.len())
            .finish()
    }
}

impl Default for SourceOptions {
    fn default() -> Self {
        Self {
            version: SOURCE_OPTIONS_VERSION,
            username: None,
            domain: None,
            login_method: None,
            trusted_cert_fingerprints: Vec::new(),
            check_on_open: false,
            extra: Map::new(),
        }
    }
}

const KNOWN_KEYS: &[&str] = &[
    "version",
    "username",
    "domain",
    "login_method",
    "trusted_cert_fingerprints",
    "check_on_open",
];

impl SourceOptions {
    /// Parses stored options; malformed or non-object JSON falls back to defaults.
    pub fn from_json_str(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) else {
            return Self::default();
        };
        let trusted_cert_fingerprints = map
            .get("trusted_cert_fingerprints")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|fp| fp.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let mut options = Self {
            version: map
                .get("version")
                .and_then(Value::as_u64)
                .map(|v| v as u32)
                .unwrap_or(SOURCE_OPTIONS_VERSION),
            username: map
                .get("username")
                .and_then(Value::as_str)
                .map(str::to_string),
            domain: map
                .get("domain")
                .and_then(Value::as_str)
                .map(str::to_string),
            login_method: map
                .get("login_method")
                .and_then(Value::as_str)
                .and_then(LoginMethod::parse),
            trusted_cert_fingerprints,
            check_on_open: map
                .get("check_on_open")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            extra: Map::new(),
        };
        for (key, value) in map {
            if !KNOWN_KEYS.contains(&key.as_str()) {
                options.extra.insert(key, value);
            }
        }
        options
    }

    /// Serializes options while retaining unknown fields.
    pub fn to_json_string(&self) -> String {
        let mut map = self.extra.clone();
        map.insert("version".into(), Value::from(self.version));
        match &self.username {
            Some(username) => {
                map.insert("username".into(), Value::from(username.clone()));
            }
            None => {
                map.remove("username");
            }
        }
        match &self.domain {
            Some(domain) => {
                map.insert("domain".into(), Value::from(domain.clone()));
            }
            None => {
                map.remove("domain");
            }
        }
        match self.login_method {
            Some(method) => {
                map.insert("login_method".into(), Value::from(method.as_str()));
            }
            None => {
                map.remove("login_method");
            }
        }
        map.insert(
            "trusted_cert_fingerprints".into(),
            Value::Array(
                self.trusted_cert_fingerprints
                    .iter()
                    .map(|fp| Value::from(fp.clone()))
                    .collect(),
            ),
        );
        map.insert("check_on_open".into(), Value::from(self.check_on_open));
        Value::Object(map).to_string()
    }

    pub fn with_check_on_open(mut self, check_on_open: bool) -> Self {
        self.check_on_open = check_on_open;
        self
    }

    /// Replaces the trusted certificate fingerprint with the newly confirmed one.
    pub fn trust_fingerprint(&mut self, fingerprint: &str) {
        let normalized = fingerprint.to_ascii_lowercase();
        self.trusted_cert_fingerprints = vec![normalized];
    }
}
