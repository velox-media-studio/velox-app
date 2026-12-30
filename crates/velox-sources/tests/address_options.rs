mod common;

use velox_model::library::SourceKind;
use velox_sources::{AddressErrorCode, LoginMethod, SourceAddress, SourceOptions};
use velox_storage::is_sensitive_option_key;

#[test]
fn smb_address_forms_and_idempotence() {
    let cases = [
        ("192.168.1.20", "smb://192.168.1.20/"),
        ("nas.local", "smb://nas.local/"),
        ("NAS:4450", "smb://nas:4450/"),
        ("NAS:445", "smb://nas/"),
        (
            "smb://NAS/影音/电影",
            "smb://nas/%E5%BD%B1%E9%9F%B3/%E7%94%B5%E5%BD%B1",
        ),
        ("\\\\NAS\\影音", "smb://nas/%E5%BD%B1%E9%9F%B3"),
        ("//nas/影音", "smb://nas/%E5%BD%B1%E9%9F%B3"),
        ("[::1]:4450", "smb://[::1]:4450/"),
        ("::1", "smb://[::1]/"),
        ("smb://nas/share/", "smb://nas/share"),
    ];
    for (input, canonical) in cases {
        let parsed = SourceAddress::parse(SourceKind::Smb, input).unwrap();
        assert_eq!(parsed.canonical, canonical, "input {input}");
        let again = SourceAddress::parse(SourceKind::Smb, &parsed.canonical).unwrap();
        assert_eq!(again.canonical, canonical, "reparse {canonical}");
    }
}

#[test]
fn webdav_address_forms_and_idempotence() {
    let cases = [
        ("nas.local", "https://nas.local/"),
        ("nas.local/dav", "https://nas.local/dav/"),
        ("nas.local/dav/", "https://nas.local/dav/"),
        ("http://NAS:8080/a b", "http://nas:8080/a%20b/"),
        ("https://nas:443/dav", "https://nas/dav/"),
        ("http://nas:80/dav", "http://nas/dav/"),
        (
            "http://[::1]:8080/中文",
            "http://[::1]:8080/%E4%B8%AD%E6%96%87/",
        ),
    ];
    for (input, canonical) in cases {
        let parsed = SourceAddress::parse(SourceKind::Webdav, input).unwrap();
        assert_eq!(parsed.canonical, canonical, "input {input}");
        let again = SourceAddress::parse(SourceKind::Webdav, &parsed.canonical).unwrap();
        assert_eq!(again.canonical, canonical, "reparse {canonical}");
    }
}

#[test]
fn credentials_are_extracted_and_never_kept_in_canonical_or_debug() {
    let parsed =
        SourceAddress::parse(SourceKind::Webdav, "https://alice:s3cr%40t@nas.local/dav").unwrap();
    assert_eq!(parsed.username.as_deref(), Some("alice"));
    assert_eq!(parsed.password.as_ref().unwrap().expose(), "s3cr@t");
    assert!(!parsed.canonical.contains("alice"));
    assert!(!parsed.canonical.contains("s3cr"));
    let debug = format!("{parsed:?}");
    assert!(!debug.contains("alice"));
    assert!(!debug.contains("s3cr"));
    assert!(!debug.contains("nas.local"));

    let smb = SourceAddress::parse(SourceKind::Smb, "smb://bob:hunter2@nas/影音").unwrap();
    assert_eq!(smb.username.as_deref(), Some("bob"));
    assert_eq!(smb.password.as_ref().unwrap().expose(), "hunter2");
    assert_eq!(smb.canonical, "smb://nas/%E5%BD%B1%E9%9F%B3");
}

#[test]
fn local_is_opaque_and_errors_have_codes_without_echoing_input() {
    let path = "/Volumes/My Disk/影音";
    let parsed = SourceAddress::parse(SourceKind::Local, path).unwrap();
    assert_eq!(parsed.canonical, path);
    let err = SourceAddress::parse(SourceKind::Smb, "   ").unwrap_err();
    assert_eq!(err.address_code(), Some(AddressErrorCode::Empty));
    assert!(!format!("{err:?}").contains("   "));
    let err = SourceAddress::parse(SourceKind::Smb, "ftp://secret-host/share").unwrap_err();
    assert_eq!(err.address_code(), Some(AddressErrorCode::InvalidScheme));
    let err = SourceAddress::parse(SourceKind::Smb, "nas:0").unwrap_err();
    assert_eq!(err.address_code(), Some(AddressErrorCode::InvalidPort));
    let err = SourceAddress::parse(SourceKind::Webdav, "https://nas/a/../b").unwrap_err();
    assert_eq!(err.address_code(), Some(AddressErrorCode::InvalidPath));
    let err = SourceAddress::parse(SourceKind::Webdav, "https://nas/a?x=1").unwrap_err();
    assert_eq!(err.address_code(), Some(AddressErrorCode::InvalidSyntax));
    let err = SourceAddress::parse(SourceKind::Webdav, "https:///nohost").unwrap_err();
    assert_eq!(err.address_code(), Some(AddressErrorCode::MissingHost));
}

#[test]
fn random_address_inputs_never_panic_and_canonicalize_idempotently() {
    let alphabet: Vec<char> = "abcXYZ0129:/\\@[]%? .-_~\u{4e2d}\u{6587}\u{1f600}\0"
        .chars()
        .collect();
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for kind in [SourceKind::Smb, SourceKind::Webdav, SourceKind::Local] {
        for _ in 0..1200 {
            let len = (next() % 40) as usize;
            let input: String = (0..len)
                .map(|_| alphabet[(next() as usize) % alphabet.len()])
                .collect();
            if let Ok(parsed) = SourceAddress::parse(kind, &input) {
                let again = SourceAddress::parse(kind, &parsed.canonical).unwrap();
                assert_eq!(again.canonical, parsed.canonical, "input {input:?}");
            }
        }
    }
}

#[test]
fn options_preserve_unknown_fields_bad_json_defaults_and_keys_are_safe() {
    let raw =
        r#"{"version":1,"username":"alice","custom_field":{"keep":true},"check_on_open":true}"#;
    let mut options = SourceOptions::from_json_str(raw);
    assert_eq!(options.username.as_deref(), Some("alice"));
    assert!(options.check_on_open);
    options.login_method = Some(LoginMethod::Digest);
    options.trust_fingerprint("AB".repeat(32).as_str());
    let rendered = options.to_json_string();
    let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(value["custom_field"]["keep"], true);
    assert_eq!(value["version"], 1);
    assert_eq!(value["login_method"], "digest");
    let keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in keys {
        assert!(!is_sensitive_option_key(key), "sensitive option key {key}");
    }
    let defaulted = SourceOptions::from_json_str("{not json");
    assert_eq!(defaulted, SourceOptions::default());
    let defaulted = SourceOptions::from_json_str("secret-token");
    assert!(!defaulted.check_on_open);
    assert!(defaulted.trusted_cert_fingerprints.is_empty());
}

#[test]
fn options_and_errors_redact_usernames_and_values() {
    let options = SourceOptions {
        username: Some("alice".into()),
        domain: Some("WORKGROUP".into()),
        ..Default::default()
    };
    let debug = format!("{options:?}");
    assert!(!debug.contains("alice"));
    assert!(!debug.contains("WORKGROUP"));
    let err = velox_sources::SourceError::PermissionDenied {
        account: Some("bob".into()),
    };
    assert_eq!(err.account_name(), Some("bob"));
    assert!(!format!("{err:?}").contains("bob"));
    assert!(!err.to_string().contains("bob"));
    let storage = velox_sources::SourceError::Storage("/secret/path".into());
    assert!(!format!("{storage:?}").contains("/secret/path"));
    assert!(!storage.to_string().contains("/secret/path"));
}
