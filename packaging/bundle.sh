#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release
contents="target/release/Todos.app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" target/Todos.iconset
cp packaging/Info.plist "$contents"
cp packaging/LICENSE-LUCIDE "$contents/Resources"
cp target/release/todolist "$contents/MacOS/todolist"
swift -module-cache-path "$PWD/target/swift-cache" packaging/icon.swift
iconutil -c icns target/Todos.iconset -o "$contents/Resources/Todos.icns"
codesign --force --sign - target/release/Todos.app
codesign --verify --strict target/release/Todos.app
echo "Built target/release/Todos.app"
