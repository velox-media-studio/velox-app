fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let jni_feature = std::env::var_os("CARGO_FEATURE_KOTLIN_JNI").is_some();
    if target_os == "android" || jni_feature {
        uniffi_bindgen_kotlin_jni::generate_scaffolding();
    }
}
