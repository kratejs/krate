//! Shared by the tests that compare with results the Go compiler wrote for
//! files of this repository (`#[path]` modules, not a crate). `sources.json`
//! has the hash of each file as Go saw it: one that was edited, moved or
//! deleted since has no expected result. Fixtures are always compared.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

/// FNV-1a of a text, whatever its line ends.
fn text_hash(text: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, &b) in text.iter().enumerate() {
        if b == b'\r' && text.get(i + 1) == Some(&b'\n') {
            continue;
        }
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Whether the file of a recorded result, by its path in the repository, is
/// still the one Go saw.
pub fn as_recorded(repo: &Path, file: &str) -> bool {
    static SOURCES: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    if !(file.starts_with("packages/") || file.starts_with("examples/")) {
        return true;
    }
    let sources = SOURCES
        .get_or_init(|| serde_json::from_str(include_str!("sources.json")).expect("sources.json"));
    sources.get(file).is_some_and(|want| {
        std::fs::read(repo.join(file)).is_ok_and(|text| text_hash(&text) == *want)
    })
}
