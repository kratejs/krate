//! Host code in Go and Rust: the functions of it that run while the app is
//! built. Each language has a program that calls them.

use std::collections::BTreeMap;
use std::path::Path;

use krate_diag::Diagnostic;
use serde::Deserialize;

use super::bake::{self, Table};
use super::{BUILD_FAILED, BUILD_VALUE, BakedCall, CompiledImport, Used, check_call};
use crate::go::Module;

/// The calls to run by their id and key, each with the first use of it, where
/// its error is shown.
pub type Asked<'u> = BTreeMap<(String, String), &'u Used>;

/// What came of a call.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Evaluated {
    ok: Option<Box<serde_json::value::RawValue>>,
    code: String,
    err: String,
}

/// The calls as the programs read them. The key of a call is the list of its
/// arguments, with numbers as JavaScript writes them: Go takes no 2.0 for an
/// integer.
pub fn calls(asked: &Asked<'_>) -> String {
    let each = asked.keys().map(|(id, key)| {
        let id = serde_json::Value::from(&**id);
        format!("{{\"id\":{id},\"args\":{key}}}")
    });
    format!("[{}]", each.collect::<Vec<_>>().join(","))
}

/// Runs the build functions with the arguments of the UI's calls. `hint` is for
/// a function that fails.
pub fn bake(
    root: &Path,
    modules: &[Module],
    imports: &[CompiledImport],
    hint: &str,
    evaluate: impl FnOnce(&Asked<'_>) -> Result<Vec<Evaluated>, Vec<Diagnostic>>,
) -> Result<(Table, Vec<BakedCall>), Vec<Diagnostic>> {
    let mut errors = Vec::new();
    let mut calls = Vec::new();
    let mut asked = Asked::new();
    for i in imports {
        let Some(module) = modules.iter().find(|m| m.import == i.file) else {
            continue;
        };
        for used in i
            .uses
            .iter()
            .filter(|u| module.build.contains(&u.what.name))
        {
            let name = &used.what.name;
            match check_call(name, used) {
                Ok(arguments) => {
                    let (id, key) = (format!("{}.{name}", module.id), bake::key(arguments));
                    calls.push(BakedCall {
                        file: krate_diag::paths::native(root.join(&used.at.file)),
                        range: used.what.range.clone(),
                        id: id.clone(),
                        key: key.clone(),
                    });
                    asked.entry((id, key)).or_insert(used);
                }
                Err(e) => errors.push(*e),
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut table = Table::default();
    if asked.is_empty() {
        return Ok((table, calls));
    }
    let outcomes = evaluate(&asked)?;
    for (((id, key), used), outcome) in asked.into_iter().zip(outcomes) {
        let call = format!("{id}({})", &key[1..key.len() - 1]);
        if !outcome.err.is_empty() {
            let message = format!(
                "build function {call} failed: {} ({})",
                outcome.err, outcome.code
            );
            errors.push(used.at.error(BUILD_FAILED, message, hint));
            continue;
        }
        let json = outcome.ok.map_or("null".into(), |v| v.get().to_owned());
        match bake::refused(&json) {
            None => table.set(&id, &key, json),
            Some(why) => {
                let message = format!("the result of build function {call} cannot be baked: {why}");
                let hint = "return less or plainer data";
                errors.push(used.at.error(BUILD_VALUE, message, hint));
            }
        }
    }
    if errors.is_empty() {
        Ok((table, calls))
    } else {
        Err(errors)
    }
}
