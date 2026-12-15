// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_translation();
        // The official framework loads this image from its own Libraries
        // directory. Keep the Mach-O identity location-relative so a complete
        // Versions/<version> tree can be installed and selected atomically;
        // an absolute Cargo target path would bind a release to the build
        // machine instead of the versioned update unit.
        println!(
            "cargo::rustc-cdylib-link-arg=-Wl,-install_name,@loader_path/Libraries/libtangent_ui.dylib"
        );
        // Native macOS AVAudioPlayer stem playback for first-run onboarding.
        println!("cargo::rustc-link-lib=framework=AVFoundation");
    }
}

// Chromium's macOS toolchain has no Swift rule. Link the system framework
// adapter into the existing UI image, with the same minimum OS as the host.
fn build_translation() {
    use std::{env, path::PathBuf, process::Command};
    println!("cargo:rerun-if-changed=native/PageTranslation.swift");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        arch => panic!("Unsupported macOS architecture {arch}"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let path = |args: &[&str]| {
        let output = Command::new("xcrun").args(args).output().expect("xcrun");
        assert!(output.status.success(), "xcrun {args:?} failed");
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    };
    let swift = path(&["--find", "swiftc"]);
    let sdk = path(&["--sdk", "macosx", "--show-sdk-path"]);
    let status = Command::new(&swift)
        .args(["-swift-version", "6", "-parse-as-library", "-emit-library", "-static", "-O"])
        .args(["-target", &format!("{arch}-apple-macosx14.0"), "-sdk"])
        .arg(&sdk)
        .args(["native/PageTranslation.swift", "-o"])
        .arg(out.join("libPageTranslation.a"))
        .status().expect("swiftc");
    assert!(status.success(), "building Apple Translation adapter");
    let clang_rt = path(&["clang", "--print-resource-dir"]).join("lib/darwin");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}/usr/lib/swift", sdk.display());
    println!("cargo:rustc-link-search=native={}/../lib/swift/macosx", swift.parent().unwrap().display());
    println!("cargo:rustc-link-search=native={}", clang_rt.display());
    println!("cargo:rustc-link-lib=static=PageTranslation");
    println!("cargo:rustc-link-lib=static=clang_rt.osx");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,Translation");
}
