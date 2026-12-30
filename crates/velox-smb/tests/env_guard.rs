mod common;

use common::TestEnv;

#[test]
fn required_mode_fails_when_environment_is_missing() {
    let keys: Vec<String> = std::env::vars()
        .map(|(key, _)| key)
        .filter(|key| key.starts_with("VELOX_SMB_TEST_"))
        .collect();
    for key in keys {
        std::env::remove_var(&key);
    }

    std::env::set_var("VELOX_SMB_TEST_REQUIRED", "1");
    let required = std::panic::catch_unwind(TestEnv::load);
    assert!(
        required.is_err(),
        "required mode must panic instead of silently skipping"
    );

    std::env::remove_var("VELOX_SMB_TEST_REQUIRED");
    assert!(
        TestEnv::load().is_none(),
        "optional mode still skips when no server is configured"
    );
}
