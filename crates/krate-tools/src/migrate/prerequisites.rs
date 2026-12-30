use super::{FileKind, PlannedFile, Report, ast, target_path};
use oxc_ast::{AstKind, ast::*};
use oxc_span::GetSpan;
use std::collections::BTreeSet;

fn edits(src: &str, mut changes: Vec<(oxc_span::Span, String)>) -> String {
    changes.sort_by_key(|e| e.0.start);
    let mut out = src.to_owned();
    for (span, replacement) in changes.into_iter().rev() {
        out.replace_range(span.start as usize..span.end as usize, &replacement);
    }
    out
}

pub(super) fn decorative_svg(src: &str, path: &str) -> String {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, ast::source_type_for(path)).parse();
    if parsed.diagnostics.has_errors() {
        return src.into();
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let mut icons = Vec::new();
    for stmt in &parsed.program.body {
        if let Statement::ImportDeclaration(d) = stmt
            && d.source.value.as_str().is_some_and(|s| s.ends_with(".svg"))
            && !d.import_kind.is_type()
        {
            for spec in d.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportDefaultSpecifier(i) = spec
                    && let Some(id) = i.local.symbol_id.get()
                {
                    icons.push(id);
                }
            }
        }
    }
    let mut changes = vec![];
    for (id, node) in semantic.nodes().iter_enumerated() {
        let AstKind::JSXElement(el) = node.kind() else {
            continue;
        };
        let tag = &el.opening_element;
        if el.closing_element.is_some()
            || !tag.attributes.is_empty()
            || tag.type_arguments.is_some()
        {
            continue;
        }
        let JSXElementName::IdentifierReference(name) = &tag.name else {
            continue;
        };
        let Some(reference) = name.reference_id.get() else {
            continue;
        };
        if !semantic
            .scoping()
            .get_reference(reference)
            .symbol_id()
            .is_some_and(|s| icons.contains(&s))
        {
            continue;
        }
        let labelled = semantic
            .nodes()
            .ancestor_kinds(id)
            .take_while(|a| matches!(a, AstKind::JSXElement(_) | AstKind::JSXFragment(_)))
            .any(|a| {
                let AstKind::JSXElement(p) = a else {
                    return false;
                };
                p.opening_element.attributes.iter().any(|attr| {
                    let JSXAttributeItem::Attribute(attr) = attr else {
                        return false;
                    };
                    matches!(&attr.name,JSXAttributeName::Identifier(n) if n.name == "aria-label")
                        && attr.value.is_some()
                })
            });
        if labelled {
            changes.push((el.span, format!(r#"<img src={{{}}} alt="" />"#, name.name)));
        }
    }
    edits(src, changes)
}

fn script_paths(src: &str, path: &str) -> String {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, ast::source_type_for(path)).parse();
    if parsed.diagnostics.has_errors() {
        return src.into();
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let mut changes = vec![];
    for node in semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        if !matches!(
            call.callee.span().source_text(src),
            "path.join" | "path.resolve"
        ) {
            continue;
        }
        let [Argument::Identifier(base), args @ ..] = call.arguments.as_slice() else {
            continue;
        };
        if base.name != "__dirname" {
            continue;
        }
        let depth = path.matches('/').count();
        if args.len() <= depth
            || !args[..depth]
                .iter()
                .all(|arg| matches!(arg,Argument::StringLiteral(s) if s.value==".."))
        {
            continue;
        }
        if let Argument::StringLiteral(s) = &args[depth]
            && s.value == "pages"
        {
            changes.push((s.span, "'src', 'pages'".into()));
        }
    }
    edits(src, changes)
}

pub(super) fn inspect(rep: &mut Report, report_steps: bool) {
    let Ok(data) = std::fs::read(super::join(&rep.root, "package.json")) else {
        return;
    };
    let Ok(pkg) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return;
    };
    let scripts = &pkg["scripts"];
    let build = scripts["build"].as_str().unwrap_or_default();
    if report_steps
        && (build.contains("&&")
            || scripts["prebuild"].is_string()
            || scripts["postbuild"].is_string())
    {
        rep.warn("Verification runs Krate directly. Review package.json build, prebuild and postbuild commands and run required generators before verifying.".to_string());
    }
    if rep.move_aside.iter().any(|p| p == "pages") {
        for step in build.split("&&") {
            let mut fields = step.split_whitespace();
            if fields.next() != Some("node") {
                continue;
            }
            let Some(name) = fields.next() else { continue };
            let name = name.strip_prefix("./").unwrap_or(name);
            if name
                .split('/')
                .any(|part| matches!(part, "." | ".." | "node_modules" | ".git" | ".krate" | ""))
            {
                continue;
            }
            if !name.ends_with(".js") && !name.ends_with(".cjs") && !name.ends_with(".mjs") {
                continue;
            }
            if rep.files.iter().any(|f| f.target == name) {
                continue;
            }
            let Ok(path) = target_path(&rep.root, name) else {
                continue;
            };
            let Ok(src) = std::fs::read_to_string(path) else {
                continue;
            };
            let out = script_paths(&src, name);
            if out != src {
                let mut file = PlannedFile::new(FileKind::Module, name, name).with_content(out);
                file.rewrites
                    .push("updated build script paths to src/pages".into());
                rep.files.push(file);
            } else if src.contains("pages") {
                rep.warn(format!(
                    "{name} may reference the moved pages tree. Review its paths before building."
                ));
            }
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Prerequisite {
    pub category: &'static str,
    pub key: String,
    pub file: String,
    pub line: usize,
    pub hint: &'static str,
}

fn references(src: &str, path: &str) -> Vec<(String, usize)> {
    if !src.contains("process") || !src.contains("env") {
        return vec![];
    }
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, ast::source_type_for(path)).parse();
    if parsed.diagnostics.has_errors() {
        return vec![];
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let mut keys = Vec::new();
    for node in semantic.nodes().iter() {
        let (obj, key, start) = match node.kind() {
            AstKind::StaticMemberExpression(m) => {
                (&m.object, m.property.name.as_str(), m.span.start)
            }
            AstKind::ComputedMemberExpression(m) => {
                let Expression::StringLiteral(s) = &m.expression else {
                    continue;
                };
                let Some(key) = s.value.as_str() else {
                    continue;
                };
                (&m.object, key, m.span.start)
            }
            _ => continue,
        };
        let Expression::StaticMemberExpression(env) = obj else {
            continue;
        };
        let Expression::Identifier(process) = &env.object else {
            continue;
        };
        if process.name != "process"
            || env.property.name != "env"
            || process
                .reference_id
                .get()
                .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
                .is_some()
            || key == "NODE_ENV"
            || key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        keys.push((
            key.to_owned(),
            1 + src[..start as usize]
                .bytes()
                .filter(|b| *b == b'\n')
                .count(),
        ));
    }
    keys
}

fn missing(root: &str, dir: &str, refs: Vec<(String, String, usize)>) -> Vec<Prerequisite> {
    let mut env = krate_config::environ::Environ::from_process();
    if !dir.is_empty() {
        env.dir = Some(dir.to_owned())
    }
    let mode = env.mode("production");
    let Ok(files) = env.load(root, &mode) else {
        return vec![Prerequisite {
            category: "configuration",
            key: "envDir".into(),
            file: ".env".into(),
            line: 1,
            hint: "Check project environment file permissions.",
        }];
    };
    let values = env.merge(&files);
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for (key, file, line) in refs {
        if values.get(&key).is_some_and(|s| !s.trim().is_empty()) || !seen.insert(key.clone()) {
            continue;
        }
        let (category, hint) = match key.as_str() {
            "POSTGRES_URL" | "DATABASE_URL" => (
                "database",
                "Set a test database URL and run the project's migrations.",
            ),
            "AUTH_SECRET" | "NEXTAUTH_SECRET" => (
                "authentication",
                "Set a private test secret before checking sign-in.",
            ),
            k if k.starts_with("STRIPE_") => {
                ("payment", "Use test credentials for billing checks.")
            }
            _ => (
                "configuration",
                "Check whether this environment variable is required for the selected routes.",
            ),
        };
        out.push(Prerequisite {
            category,
            key,
            file,
            line,
            hint,
        });
    }
    out.sort();
    out
}

pub(super) fn environment(rep: &mut Report, dir: &str) {
    let mut refs = vec![];
    let mut names = BTreeSet::new();
    for file in &rep.files {
        if !super::is_module_source(&file.target) {
            continue;
        }
        for (key, line) in references(&file.text(), &file.target) {
            names.insert(key.clone());
            refs.push((key, file.target.clone(), line));
        }
    }
    if rep
        .files
        .iter()
        .any(|f| f.kind == FileKind::Package && f.text().contains("@krate/auth"))
    {
        refs.push(("AUTH_SECRET".into(), "package.json".into(), 1));
        rep.warn("Check AUTH_SECRET and configure AUTH_URL or AUTH_TRUST_HOST for the deployment. Verify native sign-in dependencies such as bcrypt after installation.");
    }
    if !names.is_empty() {
        rep.warn(format!("Review environment variables referenced by migrated code before verification (some may be optional): {}",names.into_iter().collect::<Vec<_>>().join(", ")))
    }
    rep.prerequisites = missing(&rep.root, dir, refs);
}

pub(super) fn installed(root: &str, dir: &str) -> Vec<Prerequisite> {
    use super::packagedeps::{WalkStep, walk};
    let mut refs = Vec::new();
    walk(root, &mut |rel, name, is_dir| {
        if is_dir {
            return if super::skip_dir(name) || name.starts_with('.') {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        if !super::is_module_source(rel) || name.starts_with("next.config.") {
            return WalkStep::Continue;
        }
        if let Ok(path) = target_path(root, rel)
            && std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 2_097_152)
            && let Ok(src) = std::fs::read_to_string(path)
        {
            for (key, line) in references(&src, rel) {
                refs.push((key, rel.to_owned(), line))
            }
        }
        WalkStep::Continue
    });
    let pkg = std::fs::read(super::join(root, "package.json"))
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
        .unwrap_or_default();
    if pkg["dependencies"]["@krate/auth"].is_string() {
        refs.push(("AUTH_SECRET".into(), "package.json".into(), 1));
    }
    let mut out = missing(root, dir, refs);
    if pkg["dependencies"]["bcrypt"].is_string() {
        let base = std::path::Path::new(root).join("node_modules/bcrypt");
        let binary = ["lib/binding", "build/Release", "prebuilds"]
            .iter()
            .any(|d| {
                let path = base.join(d);
                std::fs::read_dir(path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| {
                        let p = e.path();
                        p.extension().is_some_and(|ext| ext == "node")
                            || std::fs::read_dir(p)
                                .into_iter()
                                .flatten()
                                .flatten()
                                .any(|f| f.path().extension().is_some_and(|ext| ext == "node"))
                    })
            });
        if !binary {
            out.push(Prerequisite{category:"native",key:"bcrypt".into(),file:"package.json".into(),line:1,hint:"No bcrypt binary found. Review lifecycle script policy and install a binding for this platform."})
        }
    }
    out
}

#[test]
fn migrate_settings_report_only_absent_keys_and_skip_shadowed_process() {
    let root = tempfile::tempdir().unwrap();
    let p = root.path();
    std::fs::write(p.join("app.ts"),"function local(process){return process.env.LOCAL}\nconst a=process.env.MIGRATE_PRESENT,b=process.env['MIGRATE_ABSENT'];").unwrap();
    std::fs::write(p.join(".env"), "MIGRATE_PRESENT=do-not-log").unwrap();
    std::fs::write(p.join("package.json"), r#"{"dependencies":{"bcrypt":"5"}}"#).unwrap();
    let hints = installed(p.to_str().unwrap(), "");
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0].key, "MIGRATE_ABSENT");
    assert_eq!(hints[0].line, 2);
    assert_eq!(hints[1].category, "native");
    assert!(
        !serde_json::to_string(&hints)
            .unwrap()
            .contains("do-not-log")
    );
}

#[test]
fn scoped_rewrites() {
    let src = "import Logo from './logo.svg';const a=<a aria-label='home'><div><Logo /></div></a>;function X(Logo){return <a aria-label='a'><Logo /></a>} const b=<Logo />;";
    let output = decorative_svg(src, "x.tsx");
    assert_eq!(output.matches("<img").count(), 1);
    assert_eq!(output.matches("<Logo").count(), 2);
    let src = "path.join(__dirname,'..','pages','posts'); path.join(__dirname,'pages'); // path.join(__dirname,'..','pages')";
    assert_eq!(
        script_paths(src, "scripts/rss.js")
            .matches("'src', 'pages'")
            .count(),
        1
    );
}
