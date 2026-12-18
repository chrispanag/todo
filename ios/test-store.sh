#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
# Match bundled SQLite to the Swift test runner when the SDK is newer than the host.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-$(sw_vers -productVersion | cut -d. -f1,2)}"
cargo rustc --locked --lib --features ios --crate-type staticlib
xcrun swiftc -swift-version 6 -module-cache-path "$PWD/target/swift-cache" \
    -import-objc-header ios/Todos/Todos.h ios/Todos/Contract.swift ios/Todos/TodoStore.swift ios/Todos/PhoneOutline.swift \
    ios/Todos/ListDrag.swift ios/Tests/StoreTests.swift \
    target/debug/libtodolist.a -framework CloudKit -framework AppKit -o target/test-ios-store
target/test-ios-store
