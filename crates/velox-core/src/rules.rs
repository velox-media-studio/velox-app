//! Canonical pure cross-platform rules shared between Rust, Apple (Swift), and
//! Android (Kotlin).
//!
//! Verified against `tests/vectors/source_setup_rules.json` and
//! `tests/vectors/speed_scale.json` to prevent rule drift across platforms.

use std::collections::BTreeSet;

/// Parsed SMB/WebDAV login fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLogin {
    pub domain: Option<String>,
    pub username: Option<String>,
}

/// One folder pick toggle operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPickOp {
    pub path: String,
    pub picked: bool,
}

/// Returns `true` when `address` uses unencrypted plain HTTP for a WebDAV source.
pub fn is_unencrypted_address(is_webdav: bool, address: &str) -> bool {
    is_webdav && address.trim().to_ascii_lowercase().starts_with("http://")
}

/// Splits `domain\user` for SMB sources; everything else stays a username.
pub fn parse_source_login(is_smb: bool, username: &str) -> SourceLogin {
    let trimmed = username.trim();
    if trimmed.is_empty() {
        return SourceLogin {
            domain: None,
            username: None,
        };
    }
    if !is_smb {
        return SourceLogin {
            domain: None,
            username: Some(trimmed.to_string()),
        };
    }
    let Some(slash) = trimmed.find('\\') else {
        return SourceLogin {
            domain: None,
            username: Some(trimmed.to_string()),
        };
    };
    let domain = &trimmed[..slash];
    let user = &trimmed[slash + 1..];
    if user.is_empty() {
        return SourceLogin {
            domain: None,
            username: Some(trimmed.to_string()),
        };
    }
    SourceLogin {
        domain: (!domain.is_empty()).then(|| domain.to_string()),
        username: Some(user.to_string()),
    }
}

/// Extracts the host portion from an SMB, WebDAV, UNC, or bare host/IP address.
pub fn extract_source_host(address: &str) -> String {
    let mut rest = address.trim();
    if let Some(scheme) = rest.find("://") {
        rest = &rest[scheme + 3..];
    }
    rest = rest.trim_start_matches(['/', '\\']);
    if let Some(path_idx) = rest.find(['/', '\\']) {
        rest = &rest[..path_idx];
    }
    if let Some(at) = rest.rfind('@') {
        rest = &rest[at + 1..];
    }
    if let Some(after_open) = rest.strip_prefix('[') {
        if let Some(close) = after_open.find(']') {
            return after_open[..close].to_string();
        }
    }
    // More than one colon without brackets is a bare IPv6 address.
    if rest.bytes().filter(|&b| b == b':').count() == 1 {
        if let Some(colon) = rest.find(':') {
            rest = &rest[..colon];
        }
    }
    rest.to_string()
}

/// Formats a certificate fingerprint into uppercase 4-hex-char groups (`AB12 CD34 …`).
pub fn group_cert_fingerprint(fingerprint: &str) -> String {
    let hex: Vec<char> = fingerprint
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let mut out = String::with_capacity(hex.len() + hex.len() / 4);
    for (idx, chunk) in hex.chunks(4).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        for &c in chunk {
            out.push(c);
        }
    }
    out
}

/// Returns `true` when `parent` strictly covers `path`.
pub fn is_folder_parent(parent: &str, path: &str) -> bool {
    if parent == path {
        return false;
    }
    if parent.is_empty() {
        return true;
    }
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Applies a sequence of folder pick toggles using the ancestor-coverage rule
/// and returns the sorted normalized list of picked folder paths.
pub fn normalize_folder_picks(ops: &[FolderPickOp]) -> Vec<String> {
    let mut paths = BTreeSet::<String>::new();
    for op in ops {
        let covered = paths
            .iter()
            .any(|existing| is_folder_parent(existing, &op.path));
        if covered {
            continue;
        }
        if op.picked {
            paths.retain(|existing| !is_folder_parent(&op.path, existing));
            paths.insert(op.path.clone());
        } else {
            paths.remove(&op.path);
        }
    }
    paths.into_iter().collect()
}

/// Logarithmic playback speed scale constants and helpers.
pub mod speed_scale {
    pub const MIN_RATE: f64 = 0.25;
    pub const MAX_RATE: f64 = 4.0;
    pub const SNAP: f64 = 0.08;
    pub const STEPS: [f64; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

    /// Rate used while holding down on the video.
    pub fn hold_rate(current: f64) -> f64 {
        if current >= 2.0 {
            3.0
        } else {
            2.0
        }
    }

    /// Maps playback rate (`0.25..=4.0`) to logarithmic position (`-2.0..=2.0`).
    pub fn rate_to_position(rate: f64) -> f64 {
        rate.clamp(MIN_RATE, MAX_RATE).log2()
    }

    /// Maps playback rate (`0.25..=4.0`) to normalized slider share (`0.0..=1.0`).
    pub fn rate_to_slider(rate: f64) -> f64 {
        ((rate_to_position(rate) + 2.0) / 4.0).clamp(0.0, 1.0)
    }

    /// Maps logarithmic position (`-2.0..=2.0`) to a 0.05-snapped playback rate.
    pub fn position_to_rate(position: f64) -> f64 {
        if position.abs() < SNAP {
            return 1.0;
        }
        let snapped = (2.0_f64.powf(position) * 20.0).round() / 20.0;
        snapped.clamp(MIN_RATE, MAX_RATE)
    }

    /// Maps normalized slider share (`0.0..=1.0`) to a playback rate.
    pub fn slider_to_rate(fraction: f64) -> f64 {
        let clamped = fraction.clamp(0.0, 1.0);
        position_to_rate(clamped * 4.0 - 2.0)
    }

    /// Steps up or down through the canonical speed presets.
    pub fn step_rate(rate: f64, up: bool) -> f64 {
        if up {
            STEPS
                .iter()
                .copied()
                .find(|&step| step > rate + 0.001)
                .unwrap_or(MAX_RATE)
        } else {
            STEPS
                .iter()
                .rev()
                .copied()
                .find(|&step| step < rate - 0.001)
                .unwrap_or(MIN_RATE)
        }
    }

    /// Formats a playback rate without trailing zeroes (`"1"`, `"1.25"`, `"0.5"`).
    pub fn format_rate(rate: f64) -> String {
        let mut text = format!("{rate:.2}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
}

#[cfg(test)]
mod golden_vector_tests {
    use std::path::PathBuf;

    use serde::Deserialize;

    use super::*;

    fn vectors_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("vectors")
    }

    #[derive(Deserialize)]
    struct SourceSetupVectors {
        login: Vec<LoginCase>,
        host: Vec<HostCase>,
        grouped_fingerprint: Vec<FingerprintCase>,
        is_unencrypted: Vec<UnencryptedCase>,
        folder_picks: Vec<FolderPicksCase>,
    }

    #[derive(Deserialize)]
    struct LoginCase {
        is_smb: bool,
        input: String,
        domain: Option<String>,
        username: Option<String>,
    }

    #[derive(Deserialize)]
    struct HostCase {
        address: String,
        host: String,
    }

    #[derive(Deserialize)]
    struct FingerprintCase {
        input: String,
        expected: String,
    }

    #[derive(Deserialize)]
    struct UnencryptedCase {
        is_webdav: bool,
        address: String,
        expected: bool,
    }

    #[derive(Deserialize)]
    struct FolderPickOpJson {
        path: String,
        picked: bool,
    }

    #[derive(Deserialize)]
    struct FolderPicksCase {
        name: String,
        ops: Vec<FolderPickOpJson>,
        expected: Vec<String>,
    }

    #[test]
    fn source_setup_rules_match_golden_vectors() {
        let raw = std::fs::read_to_string(vectors_dir().join("source_setup_rules.json"))
            .expect("read source_setup_rules.json");
        let vectors: SourceSetupVectors =
            serde_json::from_str(&raw).expect("parse source_setup_rules.json");

        for case in vectors.login {
            let got = parse_source_login(case.is_smb, &case.input);
            assert_eq!(
                got,
                SourceLogin {
                    domain: case.domain,
                    username: case.username,
                },
                "login case failed for {:?}",
                case.input
            );
        }

        for case in vectors.host {
            assert_eq!(
                extract_source_host(&case.address),
                case.host,
                "host case failed for {:?}",
                case.address
            );
        }

        for case in vectors.grouped_fingerprint {
            assert_eq!(
                group_cert_fingerprint(&case.input),
                case.expected,
                "fingerprint case failed for {:?}",
                case.input
            );
        }

        for case in vectors.is_unencrypted {
            assert_eq!(
                is_unencrypted_address(case.is_webdav, &case.address),
                case.expected,
                "unencrypted case failed for {:?}",
                case.address
            );
        }

        for case in vectors.folder_picks {
            let ops: Vec<FolderPickOp> = case
                .ops
                .into_iter()
                .map(|op| FolderPickOp {
                    path: op.path,
                    picked: op.picked,
                })
                .collect();
            let mut expected = case.expected;
            expected.sort();
            assert_eq!(
                normalize_folder_picks(&ops),
                expected,
                "folder_picks case failed: {}",
                case.name
            );
        }
    }

    #[derive(Deserialize)]
    struct SpeedScaleVectors {
        hold_rate: Vec<HoldRateCase>,
        rate_to_position: Vec<RateToFloatCase>,
        rate_to_slider: Vec<RateToFloatCase>,
        position_to_rate: Vec<PositionToRateCase>,
        slider_to_rate: Vec<SliderToRateCase>,
        step_rate: Vec<StepRateCase>,
        format_rate: Vec<FormatRateCase>,
    }

    #[derive(Deserialize)]
    struct HoldRateCase {
        current: f64,
        expected: f64,
    }

    #[derive(Deserialize)]
    struct RateToFloatCase {
        rate: f64,
        expected: f64,
    }

    #[derive(Deserialize)]
    struct PositionToRateCase {
        position: f64,
        expected: f64,
    }

    #[derive(Deserialize)]
    struct SliderToRateCase {
        fraction: f64,
        expected: f64,
    }

    #[derive(Deserialize)]
    struct StepRateCase {
        rate: f64,
        up: bool,
        expected: f64,
    }

    #[derive(Deserialize)]
    struct FormatRateCase {
        rate: f64,
        expected: String,
    }

    #[test]
    fn speed_scale_matches_golden_vectors() {
        let raw = std::fs::read_to_string(vectors_dir().join("speed_scale.json"))
            .expect("read speed_scale.json");
        let vectors: SpeedScaleVectors =
            serde_json::from_str(&raw).expect("parse speed_scale.json");

        for case in vectors.hold_rate {
            assert!((speed_scale::hold_rate(case.current) - case.expected).abs() < 1e-9);
        }
        for case in vectors.rate_to_position {
            assert!((speed_scale::rate_to_position(case.rate) - case.expected).abs() < 1e-6);
        }
        for case in vectors.rate_to_slider {
            assert!((speed_scale::rate_to_slider(case.rate) - case.expected).abs() < 1e-6);
        }
        for case in vectors.position_to_rate {
            assert!((speed_scale::position_to_rate(case.position) - case.expected).abs() < 1e-6);
        }
        for case in vectors.slider_to_rate {
            assert!((speed_scale::slider_to_rate(case.fraction) - case.expected).abs() < 1e-6);
        }
        for case in vectors.step_rate {
            assert!((speed_scale::step_rate(case.rate, case.up) - case.expected).abs() < 1e-6);
        }
        for case in vectors.format_rate {
            assert_eq!(speed_scale::format_rate(case.rate), case.expected);
        }
    }
}
