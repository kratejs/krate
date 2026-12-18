//! NEXT_PUBLIC_ environment variables.

use std::collections::BTreeMap;

use super::types::Report;

pub(crate) fn read_public_env(_root: &str, _extra: &[String]) -> BTreeMap<String, Vec<String>> {
    BTreeMap::new()
}

pub(crate) fn rewrite_public_env(
    _rep: &mut Report,
    _defined: &BTreeMap<String, Vec<String>>,
    _cfg: &BTreeMap<String, String>,
) -> bool {
    false
}
