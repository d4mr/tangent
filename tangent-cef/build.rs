use std::env;
use std::path::PathBuf;

fn main() {
    let cef_root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .join("cef/current");

    // Check if CEF exists
    if !cef_root.exists() {
        panic!(
            "CEF not found at {:?}. Run ./scripts/download-cef.sh first.",
            cef_root
        );
    }

    let include_path = cef_root.join("include");
    let framework_path = cef_root.join("Release/Chromium Embedded Framework.framework");

    // Tell cargo where to find the CEF framework
    println!(
        "cargo:rustc-link-search=framework={}",
        cef_root.join("Release").display()
    );
    println!("cargo:rustc-link-lib=framework=Chromium Embedded Framework");

    // Add rpath for the framework
    println!(
        "cargo:rustc-link-arg=-Wl,-rpath,{}",
        cef_root.join("Release").display()
    );

    // Generate bindings if feature enabled
    #[cfg(feature = "generate-bindings")]
    {
        let bindings = bindgen::Builder::default()
            .header(include_path.join("cef_app.h").to_str().unwrap())
            .header(include_path.join("cef_browser.h").to_str().unwrap())
            .header(include_path.join("cef_client.h").to_str().unwrap())
            .header(include_path.join("cef_render_handler.h").to_str().unwrap())
            .clang_arg(format!("-I{}", include_path.display()))
            .clang_arg("-x")
            .clang_arg("c++")
            .clang_arg("-std=c++17")
            // Only generate bindings for CEF types
            .allowlist_type("cef_.*")
            .allowlist_function("cef_.*")
            .allowlist_var("cef_.*")
            // Use C linkage for FFI
            .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
            .generate()
            .expect("Unable to generate bindings");

        let out_path = PathBuf::from(env::var("OUT_DIR").unwrap());
        bindings
            .write_to_file(out_path.join("bindings.rs"))
            .expect("Couldn't write bindings!");
    }

    // Rerun if CEF changes
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CEF_ROOT");
}
