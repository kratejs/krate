//! Scripts of pages that a build compiled ahead for the native renderer. Each is
//! a file of the app directory beside the UI, found by what it was made from: a
//! script that changed since has none, and is compiled when it is loaded.

use sha1_smol::Sha1;

/// The directory of them.
pub const DIR: &str = "scripts";
/// The origin of pages in the native renderer. The name of a script is a part of
/// its compiled form.
pub const ORIGIN: &str = "https://app.localhost";

/// The file, in the app directory, for the module that `url` gives.
pub fn file(url: &str, source: &[u8]) -> String {
    let mut hash = Sha1::new();
    hash.update(url.as_bytes());
    hash.update(&[0]);
    hash.update(source);
    format!("{DIR}/{}", hash.digest())
}

/// Puts the version of the engine before what it compiled.
pub fn seal(engine: &str, code: &[u8]) -> Vec<u8> {
    [engine.as_bytes(), b"\n", code].concat()
}

/// The compiled form, when it is for this engine.
pub fn open<'f>(file: &'f [u8], engine: &str) -> Option<&'f [u8]> {
    file.strip_prefix(engine.as_bytes())?.strip_prefix(b"\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compiled_script_belongs_to_its_source_address_and_engine() {
        let one = file("https://app.localhost/a.js", b"1");
        assert_eq!(one, file("https://app.localhost/a.js", b"1"));
        assert_ne!(one, file("https://app.localhost/a.js", b"2"));
        assert_ne!(one, file("https://app.localhost/b.js", b"1"));
        let sealed = seal("0.1", b"\n\x00code");
        assert_eq!(open(&sealed, "0.1"), Some(&b"\n\x00code"[..]));
        assert_eq!(open(&sealed, "0.10"), None);
        assert_eq!(open(b"0.1", "0.1"), None);
    }
}
