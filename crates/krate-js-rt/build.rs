//! With `web-parts`, compiles the parts of the platform into the crate.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "web-parts")]
    {
        use std::fmt::Write;
        let out = std::env::var("OUT_DIR").expect("OUT_DIR");
        let mut all = String::new();
        let mut late = String::from("pub static LATE: &[Late] = &[\n");
        let mut list = String::from("pub const ALL: &[(&str, &ModInfo)] = &[\n");
        for p in krate_native_logic::web::PARTS {
            let name = p.name;
            let _ = writeln!(
                all,
                "#[allow(warnings)]\n#[rustfmt::skip]\npub mod {name} {{ include!(concat!(env!(\"OUT_DIR\"), \"/{name}.body.rs\")); }}"
            );
            std::fs::write(format!("{out}/{name}.body.rs"), p.rust()).expect("writing a part");
            let _ = writeln!(list, "    ({:?}, &{name}::MOD),", p.name);
            if !p.late.is_empty() {
                let _ = writeln!(
                    late,
                    "    Late {{ module: &{name}::MOD, names: &{:?} }},",
                    p.late
                );
            }
        }
        list.push_str("];\n");
        list += &late;
        list.push_str("];\n");
        std::fs::write(format!("{out}/parts.rs"), all + &list).expect("writing the parts");
        fixtures(&out);
        editing(&out);
    }
}

/// The scripts of `tests/pages`, compiled, with the parts each one needs.
#[cfg(feature = "web-parts")]
fn fixtures(out: &str) {
    use std::fmt::Write;
    let dir = std::path::Path::new("tests/pages");
    println!("cargo:rerun-if-changed=tests/pages");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|f| f.strip_suffix(".js").map(str::to_string))
        .collect();
    names.sort();
    let mut all = String::from("");
    let mut list = String::from("pub const FIXTURES: &[(&str, &[&str], &ModInfo)] = &[\n");
    for name in names {
        let source = std::fs::read_to_string(dir.join(format!("{name}.js"))).expect("a script");
        let code = krate_native_logic::web::module(&format!("{name}.js"), &source);
        std::fs::write(format!("{out}/page_{name}.body.rs"), code).expect("writing a page");
        let _ = writeln!(
            all,
            "#[allow(warnings)]\n#[rustfmt::skip]\npub mod page_{name} {{ include!(concat!(env!(\"OUT_DIR\"), \"/page_{name}.body.rs\")); }}"
        );
        let parts: Vec<_> = krate_native_logic::web::needed([source.as_str()])
            .iter()
            .map(|p| p.name)
            .collect();
        let _ = writeln!(list, "    ({name:?}, &{parts:?}, &page_{name}::MOD),");
    }
    list.push_str("];\n");
    std::fs::write(format!("{out}/fixtures.rs"), all + &list).expect("writing the pages");
}

/// The scripts of the editing comparison, compiled, for its harness:
/// `KRATE_EDITING_SCRIPTS` names the directory `run.mjs --emit` wrote.
#[cfg(feature = "web-parts")]
fn editing(out: &str) {
    use std::fmt::Write;
    println!("cargo:rerun-if-env-changed=KRATE_EDITING_SCRIPTS");
    let mut names: Vec<String> = Vec::new();
    let dir = std::env::var_os("KRATE_EDITING_SCRIPTS").map(std::path::PathBuf::from);
    if let Some(dir) = &dir {
        println!("cargo:rerun-if-changed={}", dir.display());
        names = std::fs::read_dir(dir)
            .expect("the directory of the scripts")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|f| f.strip_suffix(".js").map(str::to_string))
            .collect();
        names.sort();
    }
    let mut all = String::new();
    let mut list = String::from("pub const SCRIPTS: &[(&str, &[&str], &ModInfo)] = &[\n");
    for name in names {
        let dir = dir.as_ref().expect("named");
        let source = std::fs::read_to_string(dir.join(format!("{name}.js"))).expect("a script");
        // One that cannot be compiled fails its scenario, not the others.
        let compiled = std::panic::catch_unwind(|| {
            krate_native_logic::web::module(&format!("{name}.js"), &source)
        });
        let Ok(code) = compiled else {
            println!("cargo:warning={name} is not compiled");
            continue;
        };
        std::fs::write(format!("{out}/editing_{name}.body.rs"), code).expect("writing");
        let _ = writeln!(
            all,
            "#[allow(warnings)]\n#[rustfmt::skip]\npub mod {name} {{ include!(concat!(env!(\"OUT_DIR\"), \"/editing_{name}.body.rs\")); }}"
        );
        // The recorder runs on every page of the comparison.
        let recorder = dir.join("recorder.js");
        let recorder = std::fs::read_to_string(recorder).expect("the recorder");
        let parts: Vec<_> = krate_native_logic::web::needed([source.as_str(), recorder.as_str()])
            .iter()
            .map(|p| p.name)
            .collect();
        let _ = writeln!(list, "    ({name:?}, &{parts:?}, &{name}::MOD),");
    }
    list.push_str("];\n");
    let recorder = match &dir {
        Some(dir) if dir.join("recorder.js").exists() => {
            "Some(&recorder::MOD)".to_string()
        }
        _ => "None".to_string(),
    };
    let _ = writeln!(list, "pub const RECORDER: Option<&ModInfo> = {recorder};");
    std::fs::write(format!("{out}/editing.rs"), all + &list).expect("writing the list");
}
