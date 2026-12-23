//! With `web-parts`, compiles the parts of the platform into the crate.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "web-parts")]
    {
        use std::fmt::Write;
        let out = std::env::var("OUT_DIR").expect("OUT_DIR");
        let mut all = String::new();
        let mut list = String::from("pub const ALL: &[(&str, &ModInfo)] = &[\n");
        for p in krate_native_logic::web::PARTS {
            let name = p.name;
            let _ = writeln!(
                all,
                "#[allow(warnings)]\n#[rustfmt::skip]\npub mod {name} {{ include!(concat!(env!(\"OUT_DIR\"), \"/{name}.body.rs\")); }}"
            );
            std::fs::write(format!("{out}/{name}.body.rs"), p.rust()).expect("writing a part");
            let _ = writeln!(list, "    ({:?}, &{name}::MOD),", p.name);
        }
        list.push_str("];\n");
        std::fs::write(format!("{out}/parts.rs"), all + &list).expect("writing the parts");
        fixtures(&out);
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
