set shell := ["bash", "-euo", "pipefail", "-c"]

# Quick workspace compile check
check:
    cargo check --workspace --all-targets

# Run all Rust unit tests (parser, nfo, player config/state, HTTP Range proxy)
test:
    cargo test --workspace

# Format & lint
lint:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings

# Check dependency licenses against deny.toml
deny:
    cargo deny check licenses

# Generate Kotlin & Swift UniFFI bindings from host library
bindgen:
    ./scripts/generate-bindings.sh

# Build Android .so (arm64-v8a, armeabi-v7a, x86_64) + Kotlin bindings
android:
    ./scripts/build-android.sh

# Build Android debug APK (add --install -s SERIAL through build.py)
android-debug:
    python3 apps/android/build.py debug

# Build signed or unsigned Android release APK
android-release:
    python3 apps/android/build.py release

# Run Android JVM unit tests
android-test:
    python3 apps/android/build.py test

# Build Apple XCFramework (iOS device + iOS simulator + macOS arm64) + Swift bindings
apple:
    ./scripts/build-apple.sh

# Regenerate Android XML and Apple .xcstrings from i18n/
i18n-sync:
    python3 scripts/i18n.py sync

# Validate i18n catalogs and confirm generated platform files are up to date
i18n-check:
    python3 -m unittest discover -s scripts -p 'test_i18n.py' -v
    python3 scripts/i18n.py check

# Regenerate platform theme files and sync design/ui.html from design/tokens.json
theme-sync:
    python3 design/scripts/theme.py sync

# Validate design tokens, WCAG contrast, and confirm generated theme files are up to date
theme-check:
    python3 -m unittest discover -s design/scripts -p 'test_theme.py' -v
    python3 design/scripts/theme.py check
