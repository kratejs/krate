//! The shell carries the manifest that Windows reads before it starts it; see
//! `krate-native-platform/windows.manifest`.

fn main() {
    println!("cargo:rerun-if-changed=../krate-native-platform/windows.manifest");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        let here = var("CARGO_MANIFEST_DIR");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{here}/../krate-native-platform/windows.manifest"
        );
    }
}
