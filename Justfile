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
    cargo build -p velox-ffi
    ./scripts/generate-bindings.sh

# Build Android .so (arm64-v8a, armeabi-v7a, x86_64) + Kotlin bindings
android:
    ./scripts/build-android.sh

# Build Android debug APK (add --install -s SERIAL through build.py)
android-debug:
    python3 androidApp/build.py debug

# Build signed or unsigned Android release APK
android-release:
    python3 androidApp/build.py release

# Run Android JVM unit tests
android-test:
    python3 androidApp/build.py test

# Build Apple XCFramework (iOS device + iOS simulator + macOS arm64) + Swift bindings
apple:
    ./scripts/build-apple.sh
