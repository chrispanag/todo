use std::{env, path::PathBuf, process::Command};

fn main() {
    let versions = include_str!("packaging/Version.xcconfig");
    let setting = |prefix| {
        versions
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    assert_eq!(
        setting("MARKETING_VERSION="),
        env!("CARGO_PKG_VERSION"),
        "Keep Cargo.toml and packaging/Version.xcconfig in sync"
    );
    println!(
        "cargo::rustc-env=TODOS_BUILD={}",
        setting("CURRENT_PROJECT_VERSION=")
    );
    println!("cargo::rerun-if-changed=packaging/Version.xcconfig");
    println!("cargo::rerun-if-changed=packaging/icon.swift");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let status = Command::new("swift")
        .arg("-module-cache-path")
        .arg(out.join("swift-cache"))
        .args(["packaging/icon.swift", "--about"])
        .arg(out.join("Todos.png"))
        .status()
        .expect("failed to run Swift");
    assert!(status.success(), "failed to render the Todos icon");
}
