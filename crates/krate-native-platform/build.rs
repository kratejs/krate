//! The test program opens dialogs, so it needs the manifest of a program that
//! does; see `windows.manifest`.

fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        let manifest = format!("{}/windows.manifest", var("CARGO_MANIFEST_DIR"));
        println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-tests=/MANIFESTINPUT:{manifest}");
    }
}
