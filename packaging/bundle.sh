#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
mode=$(python3 packaging/cloudkit.py)
app=target/release/Todos.app
if [ "$mode" != Off ]; then
    app="target/release/$mode/Todos.app"
fi
cargo build --locked --release
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" target/Todos.iconset
. ./packaging/Version.xcconfig
cp packaging/Info.plist "$contents"
plutil -insert CFBundleShortVersionString -string "$MARKETING_VERSION" "$contents/Info.plist"
plutil -insert CFBundleVersion -string "$CURRENT_PROJECT_VERSION" "$contents/Info.plist"
cp packaging/LICENSE-LUCIDE "$contents/Resources"
cp target/release/todolist "$contents/MacOS/todolist"
swift -module-cache-path "$PWD/target/swift-cache" packaging/icon.swift
iconutil -c icns target/Todos.iconset -o "$contents/Resources/Todos.icns"
if [ "$mode" = Off ]; then
    codesign --force --sign - "$app"
else
    python3 packaging/cloudkit.py "$app"
fi
codesign --verify --strict "$app"
echo "Built $app"
