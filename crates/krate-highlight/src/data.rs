//! The embedded chroma data (written by tools/chroma-export).

use std::collections::BTreeMap;
use std::io::Read as _;

use serde::Deserialize;

pub(crate) const LEXERS_GZ: &[u8] = include_bytes!("../data/lexers.json.gz");
pub(crate) const STYLES_GZ: &[u8] = include_bytes!("../data/styles.json.gz");

pub(crate) fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() * 8);
    let _ = flate2::read::GzDecoder::new(bytes).read_to_end(&mut out);
    out
}

#[derive(Deserialize)]
pub(crate) struct LexersFile {
    pub chroma: String,
    pub classes: Vec<String>,
    pub lexers: Vec<LexerData>,
    #[serde(default)]
    pub skipped: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct LexerData {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub filenames: Vec<String>,
    #[serde(default)]
    pub priority: f32,
    #[serde(default)]
    pub ensure_nl: bool,
    #[serde(default)]
    pub frontmatter: bool,
    #[allow(dead_code)]
    pub states: Vec<String>,
    /// The rules of each state (`Vec<Vec<RuleData>>`), read when the lexer
    /// is first used: a site shows a few of the languages.
    pub rules: Box<serde_json::value::RawValue>,
}

/// `[pattern, emitter, steps]`.
#[derive(Deserialize)]
pub(crate) struct RuleData(
    pub String,
    #[serde(default)] pub EmitData,
    #[serde(default)] pub Option<Vec<i32>>,
);

#[derive(Deserialize, Default, Clone)]
#[serde(untagged)]
pub(crate) enum EmitData {
    #[default]
    Null,
    Class(i64),
    Composite(Vec<serde_json::Value>),
}

#[derive(Deserialize)]
pub(crate) struct StylesFile {
    /// Styled classes in chroma's token type order.
    pub rank: Vec<String>,
    pub styles: BTreeMap<String, StyleData>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct StyleData {
    pub bg: String,
    pub fg: String,
    /// class: [color, background, bold, italic, underline]
    pub classes: BTreeMap<String, (String, String, bool, bool, bool)>,
}
