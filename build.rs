use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=packaging/Info.plist");
    println!("cargo::rerun-if-changed=packaging/icon.swift");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    // Embed the same metadata and artwork even when running outside Todos.app.
    for (name, key) in [
        ("TODOS_VERSION", "CFBundleShortVersionString"),
        ("TODOS_BUILD", "CFBundleVersion"),
    ] {
        let value = Command::new("plutil")
            .args(["-extract", key, "raw", "-n", "packaging/Info.plist"])
            .output()
            .expect("failed to run plutil");
        assert!(
            value.status.success(),
            "missing {key} in packaging/Info.plist"
        );
        println!(
            "cargo::rustc-env={name}={}",
            String::from_utf8(value.stdout).unwrap()
        );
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
