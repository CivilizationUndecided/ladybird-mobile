//! Links libladybird-bridge (apps/ladybird, built for the phone with tools/ladybird-cross).
//!
//! At run time the browser lives in Ladybird's prefix (/opt/ladybird/bin), so it finds the bridge and the engine's
//! libraries in ../lib, and Ladybird finds its helper processes and resources from the executable's location.

use std::{env, path::PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(bridge)");
    // Host builds (unit tests) have no bridge: src/ffi.rs stands in for it.
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("aarch64") {
        return;
    }
    println!("cargo:rustc-cfg=bridge");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    // Inside the Ladybird tree (UI/Kite/browser) or next to it (apps/browser + apps/ladybird).
    let build = env::var("LADYBIRD_BUILD").map(PathBuf::from).unwrap_or_else(|_| {
        let in_tree = manifest.join("../../../Build/phone");
        if in_tree.exists() { in_tree } else { manifest.join("../ladybird/Build/phone") }
    });
    let lib = build.join("lib");
    let vcpkg_lib = build.join("vcpkg_installed/arm64-linux-phone/lib");
    println!("cargo:rerun-if-env-changed=LADYBIRD_BUILD");
    println!("cargo:rerun-if-changed={}", lib.join("libladybird-bridge.so").display());
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=dylib=ladybird-bridge");
    // The bridge's own dependencies, for the linker to resolve (they are found through the runpath at run time).
    println!("cargo:rustc-link-arg=-Wl,-rpath-link,{}", lib.display());
    println!("cargo:rustc-link-arg=-Wl,-rpath-link,{}", vcpkg_lib.display());
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib");
}
