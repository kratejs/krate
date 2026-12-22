//! Per-file compilation with oxc: strips TypeScript, lowers JSX, and tells
//! ES modules from CommonJS files.

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, AssignmentTarget, Expression, ObjectPropertyKind, Program, Statement,
};
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{HelperLoaderMode, JsxRuntime, TransformOptions, Transformer};

use crate::error::ModuleMessage;

/// The module format a file compiled to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Esm,
    CommonJs,
}

/// A compiled file.
#[derive(Debug)]
pub(crate) struct Compiled {
    pub code: String,
    pub format: Format,
    /// Free names the module reads (require, module, exports, __dirname, ...),
    /// limited to the ones the loader cares about.
    pub free: FreeNames,
    /// Whether the module declares a default export.
    pub has_default_export: bool,
    /// Whether the source has import/export syntax or import.meta.
    pub module_syntax: bool,
    /// For CommonJS, the export names visible without running the file
    /// (`exports.x =`, `module.exports = { x }`, `Object.defineProperty`).
    pub cjs_exports: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FreeNames {
    pub require: bool,
    pub module: bool,
    pub exports: bool,
    pub dirname: bool,
    pub filename: bool,
}

/// JSX settings for compiled files.
#[derive(Debug, Clone, Default)]
pub(crate) struct JsxSettings {
    /// Automatic runtime from this package; the classic React.createElement
    /// runtime when unset.
    pub import_source: Option<String>,
}

/// Class options from the file's tsconfig, as esbuild applies them. Only
/// TypeScript files take them; the default is plain JS semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ClassOptions {
    /// experimentalDecorators: lower TypeScript legacy decorators.
    pub legacy_decorators: bool,
    /// useDefineForClassFields (false turns fields into constructor
    /// assignments and drops fields without an initializer).
    pub use_define_for_class_fields: bool,
}

impl Default for ClassOptions {
    fn default() -> Self {
        Self {
            legacy_decorators: false,
            use_define_for_class_fields: true,
        }
    }
}

/// Whether `path` is a TypeScript file (esbuild's ts loaders).
pub(crate) fn is_typescript_path(path: &Path) -> bool {
    matches!(
        ext_lower(path).as_deref(),
        Some("ts" | "mts" | "cts" | "tsx")
    )
}

/// Whether `path` is a file the compiler handles (JS/TS in any flavor).
pub(crate) fn is_script_path(path: &Path) -> bool {
    matches!(
        ext_lower(path).as_deref(),
        Some("js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx")
    )
}

pub(crate) fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

pub(crate) fn source_type_for(path: &Path) -> SourceType {
    match ext_lower(path).as_deref() {
        Some("ts" | "mts" | "cts") => SourceType::ts(),
        Some("tsx") => SourceType::tsx(),
        // esbuild accepts JSX in .js files; so does this.
        _ => SourceType::jsx(),
    }
}

/// Compiles one file. `force` picks the format; otherwise .mjs/.mts are ES
/// modules, .cjs/.cts CommonJS, and other files are CommonJS when they have
/// no import/export syntax but read require, module or exports.
///
/// Krate tier decorators are blanked first, in every file, as Go's jseval
/// loader does (offsets are kept, so error positions stay right).
pub(crate) fn compile(
    path: &Path,
    source: &str,
    jsx: &JsxSettings,
    force: Option<Format>,
    class: ClassOptions,
) -> Result<Compiled, Vec<ModuleMessage>> {
    let blanked = crate::tiers::scan_tiers(path, source).map(|s| s.source);
    let source = blanked.as_deref().unwrap_or(source);
    let allocator = Allocator::default();
    let ext = ext_lower(path);
    let module_type = source_type_for(path).with_module(true);
    let parsed = Parser::new(&allocator, source, module_type).parse();
    if parsed.diagnostics.has_errors() {
        return Err(syntax_messages(path, source, parsed.diagnostics.errors()));
    }
    let has_module_syntax =
        parsed.module_record.has_module_syntax || !parsed.module_record.import_metas.is_empty();
    let has_default_export = parsed
        .module_record
        .local_export_entries
        .iter()
        .chain(parsed.module_record.indirect_export_entries.iter())
        .any(|e| e.export_name.is_default());
    let mut program = parsed.program;

    let params_jsx =
        jsx.import_source.as_deref() == Some("krate-static-params") && source.contains('<');
    let sem = SemanticBuilder::new()
        .with_build_nodes(params_jsx)
        .with_check_syntax_error(true)
        .with_enum_eval(true)
        .build(&program);
    if sem.diagnostics.has_errors() {
        return Err(syntax_messages(path, source, sem.diagnostics.errors()));
    }
    let free = free_names(&sem.semantic);
    let format = force.unwrap_or(match ext.as_deref() {
        Some("mjs" | "mts") => Format::Esm,
        Some("cjs" | "cts") => Format::CommonJs,
        _ if !has_module_syntax && (free.require || free.module || free.exports) => {
            Format::CommonJs
        }
        _ => Format::Esm,
    });

    if format == Format::CommonJs {
        // Re-parse as a script so the transform does not add module syntax
        // and sloppy-mode code keeps working.
        drop(sem);
        return compile_as(
            path,
            source,
            jsx,
            source_type_for(path).with_commonjs(true),
            Format::CommonJs,
            has_default_export,
            has_module_syntax,
            class,
        );
    }
    // The params JSX runtime stores elements as data. Supply inert types
    // for implicit tags without loading the server renderer into QuickJS.
    let mut code = String::new();
    if params_jsx {
        for name in implicit_jsx_tags(&sem.semantic) {
            code.push_str(&format!("const {name} = Symbol.for('krate.{name}');\n"));
        }
    }
    let scoping = sem.semantic.into_scoping();
    code.push_str(&transform(
        path,
        &allocator,
        &mut program,
        scoping,
        jsx,
        source,
        class,
    )?);
    Ok(Compiled {
        code,
        format,
        free,
        has_default_export,
        module_syntax: has_module_syntax,
        cjs_exports: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn compile_as(
    path: &Path,
    source: &str,
    jsx: &JsxSettings,
    source_type: SourceType,
    format: Format,
    has_default_export: bool,
    module_syntax: bool,
    class: ClassOptions,
) -> Result<Compiled, Vec<ModuleMessage>> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed.diagnostics.has_errors() {
        return Err(syntax_messages(path, source, parsed.diagnostics.errors()));
    }
    let mut program = parsed.program;
    let cjs_exports = static_cjs_exports(&program);
    let sem = SemanticBuilder::new().with_enum_eval(true).build(&program);
    let free = free_names(&sem.semantic);
    let scoping = sem.semantic.into_scoping();
    let code = transform(path, &allocator, &mut program, scoping, jsx, source, class)?;
    Ok(Compiled {
        code,
        format,
        free,
        has_default_export,
        module_syntax,
        cjs_exports,
    })
}

/// The export names of a CommonJS program found from its top-level
/// statements alone, like Node's cjs-module-lexer (simplified).
fn static_cjs_exports(program: &Program<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for stmt in &program.body {
        let Statement::ExpressionStatement(es) = stmt else {
            continue;
        };
        let mut exprs = vec![&es.expression];
        while let Some(e) = exprs.pop() {
            match e {
                Expression::SequenceExpression(seq) => exprs.extend(seq.expressions.iter()),
                Expression::AssignmentExpression(a) => {
                    if let Some(name) = export_target(&a.left) {
                        out.push(name);
                    } else if is_module_exports_target(&a.left)
                        && let Expression::ObjectExpression(obj) = &a.right
                    {
                        for p in &obj.properties {
                            let key = match p {
                                ObjectPropertyKind::ObjectProperty(p) => Some(&p.key),
                                ObjectPropertyKind::MethodProperty(p) => Some(&p.key),
                                _ => None,
                            };
                            if let Some(n) = key.and_then(|k| k.static_name())
                                && let Some(n) = n.as_str()
                            {
                                out.push(n.to_string());
                            }
                        }
                    }
                    exprs.push(&a.right);
                }
                Expression::CallExpression(call) => {
                    // Object.defineProperty(exports, "name", ...)
                    if let Expression::StaticMemberExpression(m) = &call.callee
                        && m.property.name == "defineProperty"
                        && matches!(&m.object, Expression::Identifier(id) if id.name == "Object")
                        && let Some(Argument::Identifier(target)) = call.arguments.first()
                        && target.name == "exports"
                        && let Some(Argument::StringLiteral(name)) = call.arguments.get(1)
                        && let Some(name) = name.value.as_str()
                    {
                        out.push(name.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    out.retain(|n| n != "__esModule");
    out.sort();
    out.dedup();
    out
}

fn is_exports_object(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(id) => id.name == "exports",
        Expression::StaticMemberExpression(m) => {
            m.property.name == "exports"
                && matches!(&m.object, Expression::Identifier(id) if id.name == "module")
        }
        _ => false,
    }
}

fn is_module_exports_target(t: &AssignmentTarget<'_>) -> bool {
    matches!(t, AssignmentTarget::StaticMemberExpression(m)
        if m.property.name == "exports"
            && matches!(&m.object, Expression::Identifier(id) if id.name == "module"))
}

fn export_target(t: &AssignmentTarget<'_>) -> Option<String> {
    match t {
        AssignmentTarget::StaticMemberExpression(m) if is_exports_object(&m.object) => {
            Some(m.property.name.to_string())
        }
        AssignmentTarget::ComputedMemberExpression(m) if is_exports_object(&m.object) => {
            match &m.expression {
                Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
                _ => None,
            }
        }
        _ => None,
    }
}

fn transform<'a>(
    path: &Path,
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    scoping: oxc_semantic::Scoping,
    jsx: &JsxSettings,
    source: &str,
    class: ClassOptions,
) -> Result<String, Vec<ModuleMessage>> {
    let mut options = TransformOptions::default();
    options.jsx.display_name_plugin = false;
    // Helpers (only the legacy decorator ones are emitted with no target)
    // read from a `babelHelpers` global the runtime defines, which works
    // the same in ES modules and CommonJS wrappers.
    options.helper_loader.mode = HelperLoaderMode::External;
    if class.legacy_decorators {
        options.decorator.legacy = true;
        // esbuild has no emitDecoratorMetadata support: it never emits
        // design:type metadata, so neither does this.
        options.decorator.emit_decorator_metadata = false;
    }
    // Standard (TC39) decorators stay as written: oxc 0.163 can only lower
    // the legacy ones (its DecoratorMode is Legacy or Preserve), and Go's
    // esbuild, with no target, passes them through too, so QuickJS rejects
    // both with the same SyntaxError.
    if !class.use_define_for_class_fields {
        options.assumptions.set_public_class_fields = true;
        options.typescript.remove_class_fields_without_initializer = true;
    }
    match &jsx.import_source {
        Some(src) => {
            options.jsx.runtime = JsxRuntime::Automatic;
            options.jsx.import_source = Some(src.clone());
        }
        None => options.jsx.runtime = JsxRuntime::Classic,
    }
    let ret = Transformer::new(allocator, path, &options).build_with_scoping(scoping, program);
    if ret.diagnostics.has_errors() {
        return Err(syntax_messages(path, source, ret.diagnostics.errors()));
    }
    program.hashbang = None;
    if !class.legacy_decorators {
        unexport_decorated_classes(allocator, program);
    }
    Ok(Codegen::new().build(program).code)
}

/// Turns `export @dec class X {}` (and `export default`) into the bare
/// decorated class. Such a module can never run: the standard decorator is
/// kept for QuickJS to reject, as Go's bundle does. Go's bundle has no
/// `export` keyword there, so this makes QuickJS fail on the `@` with the
/// same message ("unexpected token in expression") instead of reporting
/// "invalid export syntax".
fn unexport_decorated_classes<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    use oxc_allocator::TakeIn;
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind};
    for stmt in program.body.iter_mut() {
        let decorated = match &*stmt {
            Statement::ExportDeclaration(e) => {
                matches!(&e.declaration, Declaration::ClassDeclaration(c) if !c.decorators.is_empty())
            }
            Statement::ExportDefaultDeclaration(e) => matches!(
                &e.declaration,
                ExportDefaultDeclarationKind::ClassDeclaration(c) if !c.decorators.is_empty()
            ),
            _ => false,
        };
        if !decorated {
            continue;
        }
        *stmt = match stmt.take_in(&allocator) {
            Statement::ExportDeclaration(e) => match e.unbox().declaration {
                Declaration::ClassDeclaration(c) => Statement::ClassDeclaration(c),
                _ => unreachable!(),
            },
            Statement::ExportDefaultDeclaration(e) => match e.unbox().declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(c) => Statement::ClassDeclaration(c),
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
    }
}

/// Built-in JSX tags without local bindings. The semantic tree must
/// include nodes so ordinary reads of global names stay untouched.
pub fn implicit_jsx_tags(
    semantic: &oxc_semantic::Semantic<'_>,
) -> std::collections::BTreeSet<&'static str> {
    const TAGS: &[&str] = &[
        "Head",
        "Icon",
        "Image",
        "Link",
        "Script",
        "Style",
        "Suspense",
        "SyntaxHighlight",
    ];
    let mut tags = std::collections::BTreeSet::new();
    for node in semantic.nodes().iter() {
        if let oxc_ast::AstKind::JSXOpeningElement(el) = node.kind()
            && let oxc_ast::ast::JSXElementName::IdentifierReference(id) = &el.name
            && let Some(name) = TAGS.iter().find(|t| **t == id.name.as_str())
            && id
                .reference_id
                .get()
                .is_some_and(|r| semantic.scoping().get_reference(r).symbol_id().is_none())
        {
            tags.insert(*name);
        }
    }
    tags
}

fn free_names(semantic: &oxc_semantic::Semantic<'_>) -> FreeNames {
    let refs = semantic.scoping().root_unresolved_references();
    let has = |n: &str| refs.keys().any(|k| k.as_str() == n);
    FreeNames {
        require: has("require"),
        module: has("module"),
        exports: has("exports"),
        dirname: has("__dirname"),
        filename: has("__filename"),
    }
}

fn syntax_messages<'d>(
    path: &Path,
    source: &str,
    errors: impl Iterator<Item = &'d oxc_diagnostics::OxcDiagnostic>,
) -> Vec<ModuleMessage> {
    errors
        .map(|d| {
            let offset = d
                .labels
                .iter()
                .find(|l| l.primary())
                .or_else(|| d.labels.first())
                .map(|l| l.offset() as usize);
            let mut m = ModuleMessage {
                file: Some(path.to_path_buf()),
                line: 0,
                col: 0,
                text: d.message.to_string(),
                line_text: String::new(),
            };
            if let Some(off) = offset {
                let (line, col, text) = locate(source, off);
                m.line = line;
                m.col = col;
                m.line_text = text;
            }
            m
        })
        .collect()
}

/// The 1-based line and column of byte offset `off` in `src`, and that line.
pub(crate) fn locate(src: &str, off: usize) -> (u32, u32, String) {
    let off = off.min(src.len());
    let before = &src.as_bytes()[..off];
    let line_start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
    let col = src
        .get(line_start..off)
        .map_or(off - line_start, |s| s.chars().count())
        + 1;
    let line_end = src[line_start..]
        .find('\n')
        .map_or(src.len(), |i| line_start + i);
    let text = src[line_start..line_end].trim_end_matches('\r').to_string();
    (line as u32, col as u32, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str, src: &str) -> Compiled {
        compile(
            Path::new(name),
            src,
            &JsxSettings::default(),
            None,
            ClassOptions::default(),
        )
        .unwrap()
    }

    #[test]
    fn strips_types_and_keeps_enums() {
        let out = c(
            "/x/a.ts",
            "import type { T } from './t';\nenum E { A = 1, B }\nexport const v: number = E.B;\n",
        );
        assert_eq!(out.format, Format::Esm);
        assert!(!out.code.contains("./t"), "{}", out.code);
        assert!(out.code.contains("E[E[\"B\"]"), "{}", out.code);
    }

    #[test]
    fn detects_commonjs() {
        let out = c(
            "/x/a.js",
            "const x = require('./b');\nmodule.exports = { x };\n",
        );
        assert_eq!(out.format, Format::CommonJs);
        let out = c(
            "/x/b.js",
            "exports.a = exports.b = void 0;\nObject.defineProperty(exports, 'c', { get() { return 1; } });\nmodule.exports.d = 1;\nexports['e'] = 2;\n",
        );
        assert_eq!(out.cjs_exports, ["a", "b", "c", "d", "e"]);
        let out = c("/x/c.cjs", "module.exports = { x, y: 1, z() {} };\n");
        assert_eq!(out.cjs_exports, ["x", "y", "z"]);
        let out = c("/x/a.js", "export const y = 1; module.exports = {};\n");
        assert_eq!(out.format, Format::Esm);
        assert!(out.free.module);
    }

    #[test]
    fn reports_line_and_column() {
        let err = compile(
            Path::new("/x/bad.ts"),
            "const a = 1;\nconst b = ;\n",
            &JsxSettings::default(),
            None,
            ClassOptions::default(),
        )
        .unwrap_err();
        assert_eq!(err[0].line, 2);
        assert_eq!(err[0].line_text, "const b = ;");
    }

    #[test]
    fn jsx_automatic_runtime() {
        let out = compile(
            Path::new("/x/a.tsx"),
            "export const el = <div a=\"1\" />;\n",
            &JsxSettings {
                import_source: Some("@krate/runtime/server".into()),
            },
            None,
            ClassOptions::default(),
        )
        .unwrap();
        assert!(
            out.code.contains("@krate/runtime/server/jsx-runtime"),
            "{}",
            out.code
        );
    }
}
