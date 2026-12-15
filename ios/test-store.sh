#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo rustc --locked --lib --features ios --crate-type staticlib
xcrun swiftc -swift-version 6 -module-cache-path "$PWD/target/swift-cache" \
    -import-objc-header ios/Todos/Todos.h ios/Todos/TodoStore.swift ios/Tests/StoreTests.swift \
    target/debug/libtodolist.a -o target/test-ios-store
target/test-ios-store
