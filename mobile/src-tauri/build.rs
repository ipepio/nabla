use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        build_ios();
    }
    tauri_build::build()
}

// Compile the tiny native adapters into the same archive as the Tauri client.
// This also works for a clean CI `ios init` and doesn't depend on a local Pod.
fn build_ios() {
    println!("cargo:rerun-if-changed=ios/device.m");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let target = env::var("TARGET").expect("Cargo target");
    let sim = target.ends_with("-sim") || target.starts_with("x86_64");
    let sdk = if sim { "iphonesimulator" } else { "iphoneos" };
    let arch = if target.starts_with("x86_64") {
        "x86_64"
    } else {
        "arm64"
    };
    let triple = format!(
        "{arch}-apple-ios16.0{}",
        if sim { "-simulator" } else { "" }
    );
    let obj = out.join("device.o");
    let ok = Command::new("xcrun")
        .args([
            "--sdk",
            sdk,
            "clang",
            "-target",
            &triple,
            "-fobjc-arc",
            "-fmodules",
            "-c",
            "ios/device.m",
            "-o",
        ])
        .arg(&obj)
        .status()
        .expect("iOS clang");
    assert!(ok.success(), "iOS adapter compilation failed");
    let ok = Command::new("xcrun")
        .args(["ar", "rcs"])
        .arg(out.join("libnabla_device.a"))
        .arg(obj)
        .status()
        .expect("iOS ar");
    assert!(ok.success(), "iOS adapter archive failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=nabla_device");
    for framework in [
        "AVFoundation",
        "LocalAuthentication",
        "UserNotifications",
        "UIKit",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
