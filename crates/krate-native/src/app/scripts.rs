//! Compiles the scripts of the pages ahead for the native renderer, whose engine
//! would do it each time a page loads.

use std::io;
use std::path::{Path, PathBuf};

use krate_jseval::bytecode;
use krate_native_proto::scripts::{DIR, ORIGIN, file, seal};
use rayon::prelude::*;

/// Smaller ones compile as fast as a file is read.
const WORTH: u64 = 2048;

/// Compiles the modules that the site build made, below `app/dist/assets`.
pub fn compile(app: &Path) -> io::Result<()> {
    let assets = app.join("dist/assets");
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    match std::fs::read_dir(&assets) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => {
            for entry in entries? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".js") && entry.metadata()?.len() >= WORTH {
                    found.push((format!("{ORIGIN}/assets/{name}"), entry.path()));
                }
            }
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(app.join(DIR))?;
    found.par_iter().try_for_each(|(url, path)| {
        let source = std::fs::read(path)?;
        // One that does not compile tells why when a page runs it.
        let Some(code) = bytecode::module(url, &source) else {
            return Ok(());
        };
        let code = seal(bytecode::engine(), &code);
        std::fs::write(app.join(file(url, &source)), code)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_native_proto::scripts::open;

    #[test]
    fn modules_of_the_site_are_compiled_and_found_by_their_source() {
        let dir = tempfile::tempdir().expect("a directory");
        let app = dir.path();
        assert!(compile(app).is_ok(), "an app without scripts");
        let assets = app.join("dist/assets");
        std::fs::create_dir_all(&assets).expect("directories");
        let long = format!("import './b.js'; export const a = '{}';", "x".repeat(3000));
        let broken = format!("export const = '{}';", "x".repeat(3000));
        for (name, text) in [
            ("a.js", &*long),
            ("bad.js", &*broken),
            ("b.js", "1"),
            ("a.css", &*long),
        ] {
            std::fs::write(assets.join(name), text).expect("written");
        }
        compile(app).expect("compiled");
        assert_eq!(
            std::fs::read_dir(app.join(DIR)).expect("scripts").count(),
            1
        );
        let name = file(&format!("{ORIGIN}/assets/a.js"), long.as_bytes());
        let code = std::fs::read(app.join(name)).expect("the file of a.js");
        assert!(open(&code, bytecode::engine()).is_some_and(|c| c.len() > 3000));
    }
}
