// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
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
