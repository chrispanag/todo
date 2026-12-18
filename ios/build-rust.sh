#!/bin/sh
# Invoked by the Todos Xcode target. Use Cargo's own dependency tracking.
set -eu
cd "$SRCROOT/.."
export PATH="$PATH:$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/usr/local/opt/rustup/bin:/opt/homebrew/bin:/usr/local/bin"
if ! command -v cargo >/dev/null; then
    echo "error: Install Rust with rustup before building Todos." >&2
    exit 1
fi

case "${TODOS_CLOUDKIT:-Off}" in
    Off) ;;
    Development|Production)
        if [ -z "${TODOS_CONTAINER:-}" ] || [ -z "${DEVELOPMENT_TEAM:-}" ] || [ -z "${CODE_SIGN_ENTITLEMENTS:-}" ]; then
            echo "error: CloudKit requires a team, container and entitlements. See packaging/CloudKit.xcconfig." >&2
            exit 1
        fi ;;
    *) echo "error: TODOS_CLOUDKIT must be Off, Development or Production." >&2; exit 1 ;;
esac

case "$PLATFORM_NAME" in
    iphoneos) triple=aarch64-apple-ios ;;
    iphonesimulator) triple=aarch64-apple-ios-sim ;;
    *) echo "error: Unsupported platform $PLATFORM_NAME" >&2; exit 1 ;;
esac
profile=debug
set --
if [ "$CONFIGURATION" = Release ]; then
    profile=release
    set -- --release
fi

# Host build scripts need the macOS SDK. Cargo selects the iOS SDK for the target.
unset SDKROOT MACOSX_DEPLOYMENT_TARGET
export CARGO_TARGET_DIR="$PWD/target"
cargo rustc --locked --lib --features ios --crate-type staticlib --target "$triple" "$@"
cp "$CARGO_TARGET_DIR/$triple/$profile/libtodolist.a" "$BUILT_PRODUCTS_DIR/libtodolist.a"
