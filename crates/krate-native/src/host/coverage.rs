//! `krate native check --scriptc`: whether scriptc can compile the host code of
//! an app, whatever runtime its config has now.

use std::path::Path;
use std::process::Command;

use krate_bundler::Bundler;
use krate_diag::{Diagnostic, Severity};
use oxc_sourcemap::SourceMap;
use serde::Deserialize;

use super::{Group, Options, SCRIPTC, split};
use crate::step::{self, Step, program};
use crate::{Project, placement};

/// What `--scriptc-fail-on` takes.
pub const LEVELS: [&str; 5] = [
    "blockers",
    "divergences",
    "dynamic",
    "dynamic-slots",
    "type-claims",
];
const REFUSED: &str = "KR7235";
const NO_TOOLCHAIN: &str = "KR7236";
/// A blocker in what Krate puts into every bundle.
const OWN: &str = "KR7237";
const FAILED: &str = "KR7234";

/// The document of `--print=diagnostics`.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Document {
    schema: String,
    schema_version: u32,
    diagnostics: Vec<Remark>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Remark {
    code: String,
    severity: String,
    scope: String,
    file: String,
    line: u32,
    column: u32,
    message: String,
    hint: String,
}

fn failed(message: String) -> Vec<Diagnostic> {
    vec![Diagnostic::error(message).with_code(FAILED)]
}

/// Runs `scriptc coverage` on the host code. None when the app has none in
/// TypeScript.
pub fn check(
    project: &Project<'_>,
    bundler: &dyn Bundler,
    level: &str,
    verbose: bool,
) -> Result<Option<Vec<Diagnostic>>, Vec<Diagnostic>> {
    let tool = program("scriptc").ok_or_else(|| {
        let message = "native.host.runtime scriptc: scriptc was not found on PATH";
        let hint = "install it with npm install -g scriptc (needs Node 24 or later)";
        vec![Diagnostic::new("krate.config", 1, 1, message, hint, "").with_code(NO_TOOLCHAIN)]
    })?;
    let mut config = project.config.clone();
    let mut native = crate::app::effective(&config);
    native.host.runtime = SCRIPTC.into();
    native.experimental.scriptc = true;
    config.native = Some(native);
    let project = Project::read(project.root, &config);
    let placed = placement::analyze(&project);
    let options = Options {
        entries: Vec::new(),
        out: crate::Code::dir_of(project.root).join("coverage"),
        bundler,
    };
    let host = split(&project, &placed, &options)?;
    let Some(group) = host.groups.iter().find(|g| g.runtime == SCRIPTC) else {
        return Ok(None);
    };

    let mut command = Command::new(tool);
    command.current_dir(project.root);
    command.arg("coverage").arg(&group.bundle);
    command.args(["--print=diagnostics", &format!("--fail-on={level}")]);
    let step = Step {
        label: "Checking the host code with scriptc",
        doing: "checking the host code with scriptc",
        lazy: true,
        ..Step::default()
    };
    let done = step::run(&step, &mut command, None, verbose)
        .map_err(|e| failed(format!("scriptc coverage: {e}")))?;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    match read(&said, project.root, group) {
        Ok(found) => Ok(Some(found)),
        // It ends with an error when it found something, too.
        Err(_) if !done.ok => Err(failed(format!(
            "scriptc coverage failed: {}",
            format!("{said}{}", done.text).trim()
        ))),
        Err(why) => Err(failed(format!("scriptc: {why}"))),
    }
}

/// Reads the document, with places in the files that people wrote.
fn read(said: &str, root: &Path, group: &Group) -> Result<Vec<Diagnostic>, String> {
    // Lines about its progress may stand around it.
    let start = said.find("{\"schema\"").or_else(|| said.find('{'));
    let json = match (start, said.rfind('}')) {
        (Some(start), Some(end)) if start < end => &said[start..=end],
        _ => said,
    };
    let document: Document =
        serde_json::from_str(json).map_err(|e| format!("reading its diagnostics: {e}"))?;
    if document.schema != "scriptc-diagnostics" {
        return Err(format!("unexpected output (schema {:?})", document.schema));
    }
    if document.schema_version != 1 {
        let version = document.schema_version;
        return Err(format!(
            "version {version} of its diagnostics is newer than this Krate understands (1)"
        ));
    }
    let map = std::fs::read_to_string(&group.map).unwrap_or_default();
    let map = SourceMap::from_json_string(&map).ok();
    let table = map.as_ref().map(SourceMap::generate_lookup_table);
    let bundle = krate_diag::paths::canonicalize(&group.bundle).ok();
    let counts = |r: &&Remark| ["reached", "preflight", ""].contains(&&*r.scope);
    let remarks = document.diagnostics.iter().filter(counts);
    Ok(remarks
        .map(|r| {
            let (mut file, mut line, mut column) = (r.file.clone(), r.line, r.column);
            let named = krate_diag::paths::canonicalize(root.join(&file)).ok();
            if let (Some(map), Some(table)) = (&map, &table)
                && named.is_some()
                && named == bundle
            {
                let at = (line.saturating_sub(1), column.saturating_sub(1));
                let token = map.lookup_source_view_token(table, at.0, at.1);
                if let Some((token, source)) = token.and_then(|t| Some((t, t.get_source()?))) {
                    (line, column) = (token.get_src_line() + 1, token.get_src_col() + 1);
                    file = source.to_owned();
                }
            } else if let Ok(below) = Path::new(&file).strip_prefix(root) {
                file = below.to_string_lossy().into_owned();
            }
            let file = file.replace('\\', "/");
            // The entry and the runtime of the bundle have names of their own.
            let own = file.starts_with("krate-host")
                || file.contains("packages/app/src/wire.ts")
                || file.contains("@krate/app/");
            let hint = if r.hint.is_empty() {
                "see https://scriptc.dev/docs/limitations; or run this code on QuickJS or Node"
            } else {
                &*r.hint
            };
            let text = std::fs::read_to_string(root.join(&file)).unwrap_or_default();
            let source = text.lines().nth(line.saturating_sub(1) as usize);
            let message = format!("scriptc {}: {}", r.code, r.message);
            let (line, column) = (line.max(1) as i64, column.max(1) as i64);
            let source = source.unwrap_or_default();
            let new = Diagnostic::new(&*file, line, column, message, hint, source)
                .with_code(if own { OWN } else { REFUSED });
            if r.severity == "warning" {
                new.with_severity(Severity::Warning)
            } else {
                new
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remarks_point_at_the_files_of_the_app() {
        let dir = tempfile::tempdir().expect("a directory");
        let root = krate_diag::paths::canonicalize(dir.path()).expect("a path");
        std::fs::write(root.join("host.js"), "a\nb\n").expect("a bundle");
        std::fs::write(root.join("page.ts"), "one\ntwo\nthree\n").expect("a file");
        let mut map = oxc_sourcemap::SourceMapBuilder::default();
        let page = map.add_source_and_content("page.ts", "one\ntwo\nthree\n");
        let own = map.add_source_and_content("node_modules/@krate/app/dist/wire.js", "");
        map.add_token(0, 0, 2, 1, Some(page), None);
        map.add_token(1, 0, 4, 0, Some(own), None);
        let map = map.into_sourcemap().to_json_string();
        std::fs::write(root.join("host.js.map"), map).expect("a map");
        let group = Group {
            runtime: SCRIPTC.into(),
            bundle: root.join("host.js"),
            map: root.join("host.js.map"),
            registered: Vec::new(),
        };
        let remark = |line, scope: &str, severity: &str| {
            serde_json::json!({"code": "SC1", "severity": severity, "scope": scope, "file": root.join("host.js"), "line": line, "column": 1, "message": "no eval"})
        };
        let all = [
            remark(1, "reached", "error"),
            remark(2, "", "warning"),
            remark(1, "unreached", "error"),
        ];
        let said = serde_json::json!({"schema": "scriptc-diagnostics", "schemaVersion": 1, "diagnostics": all});
        let said = format!("checking...\n{said}\ndone\n");
        let found = read(&said, &root, &group).expect("remarks");
        let short = |d: &Diagnostic| {
            let code = d.code.as_str().to_owned();
            (d.file.clone(), d.line, d.col, d.source.clone(), code)
        };
        assert_eq!(found.len(), 2);
        assert_eq!(
            short(&found[0]),
            ("page.ts".into(), 3, 2, "three".into(), REFUSED.into())
        );
        assert_eq!(found[0].message, "scriptc SC1: no eval");
        assert_eq!(found[1].code.as_str(), OWN);
        assert!(found[1].is_warning() && !found[0].is_warning());

        let newer = "{\"schema\":\"scriptc-diagnostics\",\"schemaVersion\":2}";
        assert!(read(newer, &root, &group).is_err_and(|e| e.contains("newer")));
        assert!(read("no json", &root, &group).is_err());
    }
}
