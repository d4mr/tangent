//! Build script for tangent-cef-helper.
//!
//! Links against the CEF framework.

use std::path::PathBuf;

fn main() {
    // Find the CEF framework
    let cef_framework = find_cef_framework();
    
    if let Some(framework_path) = cef_framework {
        let framework_dir = framework_path.parent().unwrap();
        
        println!("cargo:rustc-link-search=framework={}", framework_dir.display());
        println!("cargo:rustc-link-lib=framework=Chromium Embedded Framework");
        
        // Set rpath for runtime framework discovery
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../../../cef/current/Release");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../../Frameworks");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", framework_dir.display());
    } else {
        panic!("Could not find CEF framework. Please ensure CEF is downloaded to cef/current/");
    }
}

fn find_cef_framework() -> Option<PathBuf> {
    // Try paths relative to the project root
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let project_root = manifest_dir.parent()?;
    
    let candidates = [
        project_root.join("cef/current/Release/Chromium Embedded Framework.framework"),
    ];
    
    for candidate in &candidates {
        if candidate.exists() {
            return Some(candidate.clone());
        }
    }
    
    None
}
