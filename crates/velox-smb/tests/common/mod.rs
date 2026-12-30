#![allow(dead_code)]

use std::env;
use std::process::Command;
use std::time::Duration;

use velox_smb::{SmbAuth, SmbConfig, SmbFileSystem};

pub const MAIN_SHARE: &str = "media";
pub const RESTRICTED_SHARE: &str = "restricted";
pub const GUEST_SHARE: &str = "guest";
pub const HIDDEN_SHARE: &str = "hidden$";
pub const ENCRYPTED_SHARE: &str = "encrypted";

pub struct TestEnv {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub domain: Option<String>,
    pub restricted_user: String,
    pub restricted_password: String,
    pub disabled_user: String,
    pub disabled_password: String,
    pub empty_user: String,
    pub smb202_port: Option<u16>,
    pub smb210_port: Option<u16>,
    pub smb300_port: Option<u16>,
    pub smb311_port: Option<u16>,
    pub signing_port: Option<u16>,
    pub encryption_port: Option<u16>,
    pub smb1_port: Option<u16>,
    pub control_port: Option<u16>,
    pub sambe_ctl: Option<String>,
}

fn required_mode() -> bool {
    env::var("VELOX_SMB_TEST_REQUIRED")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

const REQUIRED_ENV: &[&str] = &[
    "VELOX_SMB_TEST_HOST",
    "VELOX_SMB_TEST_PASSWORD",
    "VELOX_SMB_TEST_RESTRICTED_PASSWORD",
    "VELOX_SMB_TEST_DISABLED_PASSWORD",
    "VELOX_SMB_TEST_SMB202_PORT",
    "VELOX_SMB_TEST_SMB210_PORT",
    "VELOX_SMB_TEST_SMB300_PORT",
    "VELOX_SMB_TEST_SMB311_PORT",
    "VELOX_SMB_TEST_SIGNING_PORT",
    "VELOX_SMB_TEST_ENCRYPTION_PORT",
    "VELOX_SMB_TEST_SMB1_PORT",
    "VELOX_SMB_TEST_CONTROL_PORT",
    "VELOX_SMB_TEST_SAMBA_DIR",
    "VELOX_SMB_TEST_SAMBA_CTL",
];

impl TestEnv {
    pub fn load() -> Option<Self> {
        if required_mode() {
            let missing: Vec<&str> = REQUIRED_ENV
                .iter()
                .copied()
                .filter(|key| env::var(key).map_or(true, |value| value.is_empty()))
                .collect();
            if !missing.is_empty() {
                panic!(
                    "VELOX_SMB_TEST_REQUIRED is set but required environment variables are missing: {}",
                    missing.join(", ")
                );
            }
        }
        let host = match env::var("VELOX_SMB_TEST_HOST") {
            Ok(v) if !v.trim().is_empty() => v,
            _ => {
                eprintln!(
                    "skipping SMB integration test: VELOX_SMB_TEST_HOST is not set; a real SMB server is required (set VELOX_SMB_TEST_REQUIRED=1 to fail instead)"
                );
                return None;
            }
        };
        let password = match env::var("VELOX_SMB_TEST_PASSWORD") {
            Ok(v) => v,
            Err(_) => {
                eprintln!(
                    "skipping SMB integration test: VELOX_SMB_TEST_PASSWORD is not set (set VELOX_SMB_TEST_REQUIRED=1 to fail instead)"
                );
                return None;
            }
        };
        let restricted_password =
            env::var("VELOX_SMB_TEST_RESTRICTED_PASSWORD").unwrap_or_default();
        let disabled_password = env::var("VELOX_SMB_TEST_DISABLED_PASSWORD").unwrap_or_default();
        let domain = env::var("VELOX_SMB_TEST_DOMAIN")
            .ok()
            .filter(|v| !v.is_empty());
        Some(Self {
            host,
            port: env_u16("VELOX_SMB_TEST_PORT").unwrap_or(445),
            user: env::var("VELOX_SMB_TEST_USER").unwrap_or_else(|_| "alice".into()),
            password,
            domain,
            restricted_user: env::var("VELOX_SMB_TEST_RESTRICTED_USER")
                .unwrap_or_else(|_| "bob".into()),
            restricted_password,
            disabled_user: env::var("VELOX_SMB_TEST_DISABLED_USER")
                .unwrap_or_else(|_| "disabled".into()),
            disabled_password,
            empty_user: env::var("VELOX_SMB_TEST_EMPTY_USER").unwrap_or_else(|_| "empty".into()),
            smb202_port: env_u16("VELOX_SMB_TEST_SMB202_PORT"),
            smb210_port: env_u16("VELOX_SMB_TEST_SMB210_PORT"),
            smb300_port: env_u16("VELOX_SMB_TEST_SMB300_PORT"),
            smb311_port: env_u16("VELOX_SMB_TEST_SMB311_PORT"),
            signing_port: env_u16("VELOX_SMB_TEST_SIGNING_PORT"),
            encryption_port: env_u16("VELOX_SMB_TEST_ENCRYPTION_PORT"),
            smb1_port: env_u16("VELOX_SMB_TEST_SMB1_PORT"),
            control_port: env_u16("VELOX_SMB_TEST_CONTROL_PORT"),
            sambe_ctl: env::var("VELOX_SMB_TEST_SAMBA_CTL")
                .ok()
                .filter(|v| !v.is_empty()),
        })
    }

    pub fn auth(&self) -> SmbAuth {
        let auth = SmbAuth::credentials(&self.user, &self.password);
        match &self.domain {
            Some(domain) => auth.with_domain(domain),
            None => auth,
        }
    }

    pub fn restricted_auth(&self) -> SmbAuth {
        let auth = SmbAuth::credentials(&self.restricted_user, &self.restricted_password);
        match &self.domain {
            Some(domain) => auth.with_domain(domain),
            None => auth,
        }
    }

    pub fn config(&self, port: u16, share: &str, auth: SmbAuth) -> SmbConfig {
        SmbConfig::new(&self.host, share, auth)
            .with_port(port)
            .with_timeout(Duration::from_secs(10))
    }

    pub fn fs(
        &self,
        port: u16,
        share: &str,
        auth: SmbAuth,
        root: &str,
        timeout: Duration,
    ) -> SmbFileSystem {
        SmbFileSystem::new(
            SmbConfig::new(&self.host, share, auth)
                .with_port(port)
                .with_root(root)
                .with_timeout(timeout),
        )
        .expect("valid test config")
    }

    pub fn main_fs(&self) -> SmbFileSystem {
        self.fs(
            self.port,
            MAIN_SHARE,
            self.auth(),
            "",
            Duration::from_secs(10),
        )
    }

    pub fn ctl(&self, command: &str, port: u16) -> Result<String, String> {
        self.ctl_extra(command, port, None)
    }

    pub fn ctl_extra(
        &self,
        command: &str,
        port: u16,
        extra: Option<&str>,
    ) -> Result<String, String> {
        let script = self
            .sambe_ctl
            .as_deref()
            .ok_or_else(|| "VELOX_SMB_TEST_SAMBA_CTL is not set".to_string())?;
        let mut command_builder = Command::new(script);
        command_builder.arg(command).arg(port.to_string());
        if let Some(extra) = extra {
            command_builder.arg(extra);
        }
        let out = command_builder
            .output()
            .map_err(|e| format!("failed to run server control script: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "server control `{command} {port}` failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn hide_share(&self, port: u16, share: &str) -> Result<(), String> {
        self.ctl_extra("hide-share", port, Some(share)).map(|_| ())
    }

    pub fn show_share(&self, port: u16, share: &str) -> Result<(), String> {
        self.ctl_extra("show-share", port, Some(share)).map(|_| ())
    }

    pub fn handles(&self, port: u16) -> Result<usize, String> {
        let out = self.ctl("handles", port)?;
        out.parse::<usize>()
            .map_err(|e| format!("invalid handle count `{out}`: {e}"))
    }

    pub fn sessions(&self, port: u16) -> Result<usize, String> {
        let out = self.ctl("sessions", port)?;
        out.parse::<usize>()
            .map_err(|e| format!("invalid session count `{out}`: {e}"))
    }

    pub fn has_ctl(&self) -> bool {
        self.sambe_ctl.is_some()
    }
}

fn env_u16(name: &str) -> Option<u16> {
    env::var(name).ok()?.trim().parse().ok()
}

pub fn pattern_byte(offset: u64) -> u8 {
    let base = (offset & !3) as u32;
    let v = base.wrapping_mul(2_654_435_761);
    let shift = ((offset % 4) * 8) as u32;
    ((v >> shift) & 0xff) as u8
}

pub fn check_pattern(offset: u64, data: &[u8]) -> bool {
    data.iter()
        .enumerate()
        .all(|(i, b)| *b == pattern_byte(offset + i as u64))
}

pub fn check_repeated_pattern(offset: u64, data: &[u8]) -> bool {
    data.iter()
        .enumerate()
        .all(|(i, b)| *b == pattern_byte((offset + i as u64) % (1024 * 1024)))
}

pub async fn write_file_via_smb(
    env: &TestEnv,
    port: u16,
    path: &str,
    data: &[u8],
) -> Result<(), String> {
    let password = env.password.clone();
    let username = env.user.clone();
    let domain = env.domain.clone().unwrap_or_default();
    let addr = format!("{}:{}", env.host, port);
    let cfg = smb2::ClientConfig {
        addr,
        username,
        password,
        domain,
        timeout: Duration::from_secs(10),
        response_timeout: Some(Duration::from_secs(10)),
        auto_reconnect: false,
        compression: false,
        dfs_enabled: false,
        require_encryption: false,
        ..Default::default()
    };
    let mut client = smb2::SmbClient::connect(cfg)
        .await
        .map_err(|e| format!("test setup connect failed: {e}"))?;
    let tree = client
        .connect_share(MAIN_SHARE)
        .await
        .map_err(|e| format!("test setup share connect failed: {e}"))?;
    tree.write_file(client.connection_mut(), path, data)
        .await
        .map_err(|e| format!("test setup write failed: {e}"))?;
    let _ = tree.disconnect(client.connection_mut()).await;
    Ok(())
}

pub async fn delete_file_via_smb(env: &TestEnv, port: u16, path: &str) -> Result<(), String> {
    let password = env.password.clone();
    let username = env.user.clone();
    let domain = env.domain.clone().unwrap_or_default();
    let cfg = smb2::ClientConfig {
        addr: format!("{}:{}", env.host, port),
        username,
        password,
        domain,
        timeout: Duration::from_secs(10),
        response_timeout: Some(Duration::from_secs(10)),
        auto_reconnect: false,
        compression: false,
        dfs_enabled: false,
        require_encryption: false,
        ..Default::default()
    };
    let mut client = smb2::SmbClient::connect(cfg)
        .await
        .map_err(|e| format!("test setup connect failed: {e}"))?;
    let tree = client
        .connect_share(MAIN_SHARE)
        .await
        .map_err(|e| format!("test setup share connect failed: {e}"))?;
    tree.delete_file(client.connection_mut(), path)
        .await
        .map_err(|e| format!("test setup delete failed: {e}"))?;
    let _ = tree.disconnect(client.connection_mut()).await;
    Ok(())
}
