//! Which exports of a module are custom hooks compiled with it.
//!
//! A compiled hook takes getters and returns one, so its callers must know
//! it is one. The name alone does not tell: a module can export a
//! package's hook, and a hook under another name.

use std::collections::BTreeMap;

use oxc_ast::ast::*;

use super::api::is_hook_name;

/// What a module exports under a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookExport {
    /// A hook defined in the module, and how many arguments its callers
    /// must pass (see [`needed_arguments`]).
    Hook(usize),
    /// What another module exports (`default` for its default export).
    From { specifier: String, name: String },
    /// Not a function written in the module: a call's result, a property.
    Unknown,
}

/// The exports of a module that are or may be hooks, by exported name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookExports {
    pub names: BTreeMap<String, HookExport>,
    /// The specifiers of its `export * from`.
    pub stars: Vec<String>,
}

/// How many arguments a hook's callers must pass: a parameter without a
/// default is called as a getter, so it cannot be left out.
pub fn needed_arguments(params: &FormalParameters<'_>) -> usize {
    params
        .items
        .iter()
        .rposition(|p| p.initializer.is_none())
        .map_or(0, |i| i + 1)
}

/// The names imports bind: the specifier, and the imported name (None for
/// a namespace).
fn imports<'p>(program: &'p Program<'_>) -> BTreeMap<&'p str, (&'p str, Option<String>)> {
    let mut out = BTreeMap::new();
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        let from = d.source.value.as_str().unwrap_or("");
        for s in d.specifiers.iter().flatten() {
            let name = match s {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    Some(s.imported.name().to_string())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => Some("default".into()),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => None,
            };
            out.insert(s.local().name.as_str(), (from, name));
        }
    }
    out
}

struct Module<'p> {
    imports: BTreeMap<&'p str, (&'p str, Option<String>)>,
    /// Top-level functions and constants.
    functions: BTreeMap<&'p str, usize>,
    values: BTreeMap<&'p str, &'p Expression<'p>>,
}

impl<'p> Module<'p> {
    fn declaration(&mut self, d: &'p Declaration<'p>) {
        match d {
            Declaration::FunctionDeclaration(f) => self.function(f),
            Declaration::VariableDeclaration(v) => self.variables(v),
            _ => {}
        }
    }

    fn function(&mut self, f: &'p Function<'p>) {
        if let Some(id) = &f.id {
            self.functions
                .insert(id.name.as_str(), needed_arguments(&f.params));
        }
    }

    fn variables(&mut self, v: &'p VariableDeclaration<'p>) {
        for d in &v.declarations {
            if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
                self.values.insert(id.name.as_str(), init);
            }
        }
    }

    /// What the module's binding `name` is; None when it is no hook.
    fn binding(&self, name: &str, depth: usize) -> Option<HookExport> {
        if let Some((from, imported)) = self.imports.get(name) {
            return Some(match imported {
                Some(imported) => HookExport::From {
                    specifier: (*from).to_owned(),
                    name: imported.clone(),
                },
                None => HookExport::Unknown,
            });
        }
        if let Some(n) = self.functions.get(name) {
            return is_hook_name(name).then_some(HookExport::Hook(*n));
        }
        let hook = is_hook_name(name);
        match self.values.get(name)?.get_inner_expression() {
            Expression::ArrowFunctionExpression(f) => {
                hook.then(|| HookExport::Hook(needed_arguments(&f.params)))
            }
            Expression::FunctionExpression(f) => {
                hook.then(|| HookExport::Hook(needed_arguments(&f.params)))
            }
            // `export const createX = useX;`
            Expression::Identifier(id) if depth < 8 => self.binding(id.name.as_str(), depth + 1),
            // `export const useX = engine.useX;`
            Expression::StaticMemberExpression(m)
                if let Expression::Identifier(ns) = &m.object
                    && let Some((from, None)) = self.imports.get(ns.name.as_str()) =>
            {
                Some(HookExport::From {
                    specifier: (*from).to_owned(),
                    name: m.property.name.to_string(),
                })
            }
            _ => hook.then_some(HookExport::Unknown),
        }
    }
}

/// [`HookExports`] of a module's source; empty when it does not parse.
pub fn hook_exports(path: &str, source: &str) -> HookExports {
    let mut out = HookExports::default();
    if !source.contains("export") {
        return out;
    }
    krate_frontend::with_allocator(|alloc| {
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return;
        }
        let program = &ret.program;
        let mut m = Module {
            imports: imports(program),
            functions: BTreeMap::new(),
            values: BTreeMap::new(),
        };
        for stmt in &program.body {
            match stmt {
                Statement::FunctionDeclaration(f) => m.function(f),
                Statement::VariableDeclaration(v) => m.variables(v),
                Statement::ExportDeclaration(e) => m.declaration(&e.declaration),
                Statement::ExportDefaultDeclaration(e) => {
                    if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &e.declaration {
                        m.function(f);
                    }
                }
                _ => {}
            }
        }
        let mut add = |name: String, hook: Option<HookExport>| {
            if let Some(h) = hook {
                out.names.insert(name, h);
            }
        };
        let mut stars = Vec::new();
        for stmt in &program.body {
            match stmt {
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::FunctionDeclaration(f) => {
                        if let Some(id) = &f.id {
                            add(id.name.to_string(), m.binding(id.name.as_str(), 0));
                        }
                    }
                    Declaration::VariableDeclaration(v) => {
                        for id in v
                            .declarations
                            .iter()
                            .flat_map(|d| d.id.get_binding_identifiers())
                        {
                            add(id.name.to_string(), m.binding(id.name.as_str(), 0));
                        }
                    }
                    _ => {}
                },
                Statement::ExportNamedDeclaration(e) => {
                    for s in &e.specifiers {
                        add(
                            s.exported.name().to_string(),
                            m.binding(s.local.name().as_str(), 0),
                        );
                    }
                }
                Statement::ExportFromDeclaration(e) => {
                    let from = e.source.value.as_str().unwrap_or("");
                    for s in &e.specifiers {
                        add(
                            s.exported.name().to_string(),
                            Some(HookExport::From {
                                specifier: from.to_owned(),
                                name: s.local.name().to_string(),
                            }),
                        );
                    }
                }
                Statement::ExportAllDeclaration(e) if e.exported.is_none() => {
                    stars.push(e.source.value.as_str().unwrap_or("").to_owned());
                }
                Statement::ExportDefaultDeclaration(e) => {
                    let hook = match &e.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            f.id.as_ref().and_then(|id| m.binding(id.name.as_str(), 0))
                        }
                        d => match d.as_expression().map(Expression::get_inner_expression) {
                            Some(Expression::Identifier(id)) => m.binding(id.name.as_str(), 0),
                            _ => None,
                        },
                    };
                    add("default".to_owned(), hook);
                }
                _ => {}
            }
        }
        out.stars = stars;
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_say_where_a_hook_comes_from() {
        let src = "import { useQuery as q } from 'query';\nimport * as engine from '@krate/three/engine';\nimport useDef from './def';\nexport function useA(a: number, b?: string) { return a; }\nexport const useB = (a = 1, { b } = {}) => a;\nexport const createA = useA;\nexport const useThree = engine.useThree;\nexport const useStore = create(() => 1);\nexport function helper(a) { return a; }\nexport { q as useQuery, useDef };\nexport { useDeep as useDeeper, plain } from './deep';\nexport * from './all';\nexport default useA;\n";
        let e = hook_exports("hooks.ts", src);
        let from = |specifier: &str, name: &str| HookExport::From {
            specifier: specifier.into(),
            name: name.into(),
        };
        assert_eq!(
            e.names.into_iter().collect::<Vec<_>>(),
            [
                ("createA", HookExport::Hook(2)),
                ("default", HookExport::Hook(2)),
                ("plain", from("./deep", "plain")),
                ("useA", HookExport::Hook(2)),
                ("useB", HookExport::Hook(0)),
                ("useDeeper", from("./deep", "useDeep")),
                ("useDef", from("./def", "default")),
                ("useQuery", from("query", "useQuery")),
                ("useStore", HookExport::Unknown),
                ("useThree", from("@krate/three/engine", "useThree")),
            ]
            .map(|(n, h)| (n.to_owned(), h))
        );
        assert_eq!(e.stars, ["./all"]);
    }
}
