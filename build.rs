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
    println!("cargo::rerun-if-changed=src/cloudkit/CloudKit.h");
    println!("cargo::rerun-if-changed=src/cloudkit/CloudKit.m");
    let mut native = cc::Build::new();
    native.flag("-fobjc-arc").flag("-fblocks");
    native
        .clone()
        .file("src/cloudkit/CloudKit.m")
        .compile("todos_cloudkit");
    println!("cargo::rustc-link-lib=framework=CloudKit");
    println!("cargo::rustc-link-lib=framework=Foundation");
    // Only the Rust test target links the separate CloudKit test archive.
    println!("cargo::rerun-if-changed=src/cloudkit/Fake.m");
    println!("cargo::rerun-if-changed=src/cloudkit/Development.m");
    native
        .cargo_metadata(false)
        .file("src/cloudkit/Fake.m")
        .file("src/cloudkit/Development.m")
        .compile("todos_cloudkit_tests");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo::rustc-link-lib=framework=AppKit");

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
