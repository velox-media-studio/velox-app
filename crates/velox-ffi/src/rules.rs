//! UniFFI exports for canonical pure rules in `velox_core::rules`.

use velox_core::rules::{self, speed_scale, FolderPickOp};

/// Parsed login fields returned by `parse_source_login`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSourceLogin {
    pub domain: Option<String>,
    pub username: Option<String>,
}

/// One folder pick toggle passed to `normalize_folder_picks`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFolderPickOp {
    pub path: String,
    pub picked: bool,
}

#[uniffi::export]
pub fn parse_source_login(is_smb: bool, username: String) -> FfiSourceLogin {
    let parsed = rules::parse_source_login(is_smb, &username);
    FfiSourceLogin {
        domain: parsed.domain,
        username: parsed.username,
    }
}

#[uniffi::export]
pub fn extract_source_host(address: String) -> String {
    rules::extract_source_host(&address)
}

#[uniffi::export]
pub fn group_cert_fingerprint(fingerprint: String) -> String {
    rules::group_cert_fingerprint(&fingerprint)
}

#[uniffi::export]
pub fn is_unencrypted_source_address(is_webdav: bool, address: String) -> bool {
    rules::is_unencrypted_address(is_webdav, &address)
}

#[uniffi::export]
pub fn normalize_folder_picks(ops: Vec<FfiFolderPickOp>) -> Vec<String> {
    let mapped: Vec<FolderPickOp> = ops
        .into_iter()
        .map(|op| FolderPickOp {
            path: op.path,
            picked: op.picked,
        })
        .collect();
    rules::normalize_folder_picks(&mapped)
}

#[uniffi::export]
pub fn speed_hold_rate(current: f64) -> f64 {
    speed_scale::hold_rate(current)
}

#[uniffi::export]
pub fn speed_rate_to_position(rate: f64) -> f64 {
    speed_scale::rate_to_position(rate)
}

#[uniffi::export]
pub fn speed_position_to_rate(position: f64) -> f64 {
    speed_scale::position_to_rate(position)
}

#[uniffi::export]
pub fn speed_step_rate(rate: f64, up: bool) -> f64 {
    speed_scale::step_rate(rate, up)
}

#[uniffi::export]
pub fn speed_format_rate(rate: f64) -> String {
    speed_scale::format_rate(rate)
}
