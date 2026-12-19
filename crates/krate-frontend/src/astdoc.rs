//! The kind-tagged AST document of Go's `internal/astjson`, built from the
//! oxc AST.
//!
//! Every node becomes an object with a `kind` discriminator and the fields of
//! Go's `ast` package node of that kind (camelCase keys, every field present,
//! `null` for absent nodes and `[]` for empty lists). Positions are Go's: a
//! 1-based line, a 1-based UTF-16 column and a byte offset. TypeScript-only
//! syntax is erased as Go's parser erases it. Plugins (AfterParse), MCP's
//! `read_page` and the source analyses of the MCP tools read this document.

use oxc_ast::ast::*;
use oxc_span::GetSpan;
use serde_json::{Map, Value, json};

/// Line starts of a source, for Go's line and UTF-16 column positions.
pub struct LineIndex<'s> {
    src: &'s str,
    starts: Vec<usize>,
}

impl<'s> LineIndex<'s> {
    pub fn new(src: &'s str) -> Self {
        let mut starts = vec![0];
        let bytes = src.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => starts.push(i + 1),
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                    starts.push(i + 1);
                }
                0xE2 if bytes.get(i + 1) == Some(&0x80)
                    && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9)) =>
                {
                    i += 2;
                    starts.push(i + 1);
                }
                _ => {}
            }
            i += 1;
        }
        LineIndex { src, starts }
    }

    /// The 1-based line and UTF-16 column of byte offset `off`.
    pub fn line_col(&self, off: usize) -> (usize, usize) {
        let off = off.min(self.src.len());
        let line = self.starts.partition_point(|&s| s <= off);
        let start = self.starts[line - 1];
        let col = self
            .src
            .get(start..off)
            .map_or(0, |s| s.chars().map(char::len_utf16).sum::<usize>());
        (line, col + 1)
    }
}

/// Encodes a parsed program as Go's AST document.
pub fn encode_program(program: &Program<'_>, source: &str) -> Value {
    let enc = Encoder {
        lines: LineIndex::new(source),
        src: source,
    };
    let mut body = Vec::new();
    for d in &program.directives {
        body.push(enc.directive(d));
    }
    for s in &program.body {
        enc.stmt_into(s, &mut body);
    }
    // Go's program position is its first token's.
    let first = program
        .directives
        .first()
        .map(|d| d.span.start)
        .into_iter()
        .chain(program.body.first().map(|s| s.span().start))
        .min()
        .unwrap_or(source.len() as u32);
    node(
        "Program",
        json!({
            "position": enc.pos(first),
            "body": body,
            "tier": "",
            "rendererDefault": false,
        }),
    )
}

/// Whether the program has TypeScript-only syntax, which the document
/// erases (Go's `dropped > 0`, read_page's lossyTypes).
pub fn drops_types(program: &Program<'_>) -> bool {
    struct Finder(bool);
    impl<'a> oxc_ast_visit::Visit<'a> for Finder {
        fn enter_node(&mut self, kind: oxc_ast::AstKind<'a>) {
            if !self.0 && format!("{:?}", kind.ty()).starts_with("TS") {
                self.0 = true;
            }
        }
    }
    let mut f = Finder(false);
    oxc_ast_visit::Visit::visit_program(&mut f, program);
    f.0
}

struct Encoder<'s> {
    lines: LineIndex<'s>,
    src: &'s str,
}

/// A node object with its keys sorted, as Go encodes the document's maps.
fn node(kind: &str, fields: Value) -> Value {
    let mut entries: Vec<(String, Value)> = match fields {
        Value::Object(m) => m.into_iter().collect(),
        _ => Vec::new(),
    };
    entries.push(("kind".into(), Value::String(kind.into())));
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Object(entries.into_iter().collect::<Map<String, Value>>())
}

fn zero_pos() -> Value {
    json!({"col": 0, "line": 0, "offset": 0})
}

fn pos_of(v: &Value) -> Value {
    v.get("position").cloned().unwrap_or_else(zero_pos)
}

fn lit(kind: u8, value: &str, pos: Value) -> Value {
    node(
        "Literal",
        json!({"position": pos, "literalKind": kind, "value": value}),
    )
}

const STRING_LIT: u8 = 0;
const NUMBER_LIT: u8 = 1;
const BOOL_LIT: u8 = 2;
const NULL_LIT: u8 = 3;
const REGEXP_LIT: u8 = 4;

impl Encoder<'_> {
    fn pos(&self, off: u32) -> Value {
        let (line, col) = self.lines.line_col(off as usize);
        json!({"col": col, "line": line, "offset": off})
    }

    fn text(&self, span: oxc_span::Span) -> &str {
        &self.src[span.start as usize..span.end as usize]
    }

    fn ident(&self, name: &str, off: u32) -> Value {
        node(
            "Identifier",
            json!({"position": self.pos(off), "name": name}),
        )
    }

    fn directive(&self, d: &Directive<'_>) -> Value {
        let l = lit(
            STRING_LIT,
            &str_value(&d.expression),
            self.pos(d.expression.span.start),
        );
        node(
            "ExprStmt",
            json!({"position": self.pos(d.span.start), "expression": l}),
        )
    }

    // Statements

    fn stmts(&self, list: &[Statement<'_>]) -> Vec<Value> {
        let mut out = Vec::new();
        for s in list {
            self.stmt_into(s, &mut out);
        }
        out
    }

    fn body_of(&self, s: &Statement<'_>) -> Vec<Value> {
        match s {
            Statement::BlockStatement(b) => self.stmts(&b.body),
            other => {
                let mut out = Vec::new();
                self.stmt_into(other, &mut out);
                out
            }
        }
    }

    fn fn_body(&self, body: Option<&FunctionBody<'_>>) -> Vec<Value> {
        let Some(body) = body else { return Vec::new() };
        let mut out: Vec<Value> = body.directives.iter().map(|d| self.directive(d)).collect();
        out.extend(self.stmts(&body.statements));
        out
    }

    fn stmt(&self, s: &Statement<'_>) -> Option<Value> {
        let mut out = Vec::new();
        self.stmt_into(s, &mut out);
        out.pop()
    }

    fn stmt_into(&self, s: &Statement<'_>, out: &mut Vec<Value>) {
        let p = |off: u32| self.pos(off);
        let v = match s {
            Statement::ExpressionStatement(e) => {
                let expr = self.expr(&e.expression);
                node(
                    "ExprStmt",
                    json!({"position": pos_of(&expr), "expression": expr}),
                )
            }
            Statement::VariableDeclaration(v) => {
                if v.declare {
                    return;
                }
                self.var_stmt(v)
            }
            Statement::FunctionDeclaration(f) => {
                if f.body.is_none() {
                    return;
                }
                self.fn_decl(f, false)
            }
            Statement::ClassDeclaration(c) => {
                if c.declare {
                    return;
                }
                self.class_decl(c)
            }
            Statement::ReturnStatement(r) => node(
                "ReturnStmt",
                json!({"position": p(r.span.start), "value": r.argument.as_ref().map(|a| self.expr(a))}),
            ),
            Statement::IfStatement(i) => node(
                "IfStmt",
                json!({
                    "position": p(i.span.start),
                    "test": self.expr(&i.test),
                    "consequent": self.body_of(&i.consequent),
                    "alternate": i.alternate.as_ref().map_or_else(Vec::new, |a| self.body_of(a)),
                }),
            ),
            Statement::BlockStatement(b) => node(
                "BlockStmt",
                json!({"position": p(b.span.start), "body": self.stmts(&b.body)}),
            ),
            Statement::ForStatement(f) => {
                let init = f.init.as_ref().map(|i| match i {
                    ForStatementInit::VariableDeclaration(v) => self.var_stmt(v),
                    other => {
                        let e = self.expr(other.to_expression());
                        node("ExprStmt", json!({"position": pos_of(&e), "expression": e}))
                    }
                });
                node(
                    "ForStmt",
                    json!({
                        "position": p(f.span.start),
                        "init": init,
                        "test": f.test.as_ref().map(|t| self.expr(t)),
                        "update": f.update.as_ref().map(|u| self.expr(u)),
                        "body": self.body_of(&f.body),
                    }),
                )
            }
            Statement::ForInStatement(f) => {
                self.for_in(f.span.start, false, &f.left, &f.right, &f.body, false)
            }
            Statement::ForOfStatement(f) => {
                self.for_in(f.span.start, f.r#await, &f.left, &f.right, &f.body, true)
            }
            Statement::WhileStatement(w) => node(
                "WhileStmt",
                json!({"position": p(w.span.start), "test": self.expr(&w.test), "body": self.body_of(&w.body)}),
            ),
            Statement::DoWhileStatement(w) => node(
                "DoWhileStmt",
                json!({"position": p(w.span.start), "body": self.body_of(&w.body), "test": self.expr(&w.test)}),
            ),
            Statement::SwitchStatement(sw) => {
                let cases: Vec<Value> = sw
                    .cases
                    .iter()
                    .map(|c| {
                        node(
                            "CaseClause",
                            json!({
                                "position": p(c.span.start),
                                "test": c.test.as_ref().map(|t| self.expr(t)),
                                "body": self.stmts(&c.consequent),
                            }),
                        )
                    })
                    .collect();
                node(
                    "SwitchStmt",
                    json!({"position": p(sw.span.start), "discriminant": self.expr(&sw.discriminant), "cases": cases}),
                )
            }
            Statement::TryStatement(t) => {
                let catch = t.handler.as_ref().map(|h| {
                    let (param, target) = match &h.param {
                        None => (String::new(), Value::Null),
                        Some(cp) => match &cp.pattern {
                            BindingPattern::BindingIdentifier(id) => {
                                (id.name.to_string(), Value::Null)
                            }
                            pat => (self.pattern_text(pat), self.binding(pat)),
                        },
                    };
                    node(
                        "CatchClause",
                        json!({
                            "position": p(h.span.start),
                            "param": param,
                            "paramTarget": target,
                            "body": self.stmts(&h.body.body),
                        }),
                    )
                });
                node(
                    "TryStmt",
                    json!({
                        "position": p(t.span.start),
                        "body": self.stmts(&t.block.body),
                        "catch": catch,
                        "finally": t.finalizer.as_ref().map_or_else(Vec::new, |f| self.stmts(&f.body)),
                    }),
                )
            }
            Statement::ThrowStatement(t) => node(
                "ThrowStmt",
                json!({"position": p(t.span.start), "value": self.expr(&t.argument)}),
            ),
            Statement::BreakStatement(b) => node(
                "BreakStmt",
                json!({"position": p(b.span.start), "label": b.label.as_ref().map_or("", |l| l.name.as_str())}),
            ),
            Statement::ContinueStatement(b) => node(
                "ContinueStmt",
                json!({"position": p(b.span.start), "label": b.label.as_ref().map_or("", |l| l.name.as_str())}),
            ),
            Statement::LabeledStatement(l) => node(
                "LabeledStmt",
                json!({"position": p(l.span.start), "label": l.label.name.as_str(), "body": self.stmt(&l.body)}),
            ),
            Statement::EmptyStatement(e) => node("EmptyStmt", json!({"position": p(e.span.start)})),
            Statement::WithStatement(w) => node(
                "WithStmt",
                json!({"position": p(w.span.start), "object": self.expr(&w.object), "body": self.body_of(&w.body)}),
            ),
            Statement::DebuggerStatement(d) => {
                node("DebuggerStmt", json!({"position": p(d.span.start)}))
            }
            Statement::ImportDeclaration(i) => match self.import_stmt(i) {
                Some(v) => v,
                None => return,
            },
            Statement::ExportNamedDeclaration(e) => match self.export_named(e) {
                Some(v) => v,
                None => return,
            },
            Statement::ExportFromDeclaration(e) => match self.export_from(e) {
                Some(v) => v,
                None => return,
            },
            Statement::ExportDeclaration(e) => match self.export_decl(e) {
                Some(v) => v,
                None => return,
            },
            Statement::ExportDefaultDeclaration(e) => match self.export_default(e) {
                Some(v) => v,
                None => return,
            },
            Statement::ExportAllDeclaration(e) => {
                if e.export_kind.is_type() {
                    return;
                }
                let mut m = self.export_base(e.span.start);
                // Go marks `export * as ns` a star re-export too.
                m["starReexport"] = json!(true);
                m["namespace"] = json!(
                    e.exported
                        .as_ref()
                        .map_or(String::new(), |n| n.name().to_string())
                );
                m["reexportSource"] = json!(self.text(e.source.span));
                m["attributes"] = self.attributes(e.with_clause.as_deref());
                node("ExportStmt", m)
            }
            // TypeScript-only declarations are erased.
            _ => return,
        };
        out.push(v);
    }

    fn for_in(
        &self,
        start: u32,
        is_await: bool,
        left: &ForStatementLeft<'_>,
        right: &Expression<'_>,
        body: &Statement<'_>,
        of: bool,
    ) -> Value {
        let (left, keyword) = match left {
            ForStatementLeft::VariableDeclaration(v) => {
                let target = match v.declarations.first().map(|d| &d.id) {
                    None => Value::Null,
                    Some(BindingPattern::BindingIdentifier(id)) => {
                        self.ident(id.name.as_str(), v.span.start)
                    }
                    Some(pat) => self.binding(pat),
                };
                (target, var_keyword(v.kind).to_string())
            }
            other => (
                self.assign_target(other.to_assignment_target()),
                String::new(),
            ),
        };
        node(
            "ForInStmt",
            json!({
                "position": self.pos(start),
                "await": is_await,
                "left": left,
                "right": self.expr(right),
                "body": self.body_of(body),
                "isForOf": of,
                "keyword": keyword,
            }),
        )
    }

    fn var_stmt(&self, v: &VariableDeclaration<'_>) -> Value {
        let decls: Vec<Value> = v.declarations.iter().map(|d| self.var_decl(d)).collect();
        node(
            "VarStmt",
            json!({
                "position": self.pos(v.span.start),
                "variableKind": var_kind(v.kind),
                "decls": decls,
            }),
        )
    }

    fn var_decl(&self, d: &VariableDeclarator<'_>) -> Value {
        let init = d.init.as_ref().map(|e| self.expr(e));
        let mut m = json!({
            "target": null,
            "name": "",
            "names": [],
            "isDestructuring": false,
            "pattern": "",
            "restName": "",
            "init": init,
            "tier": "",
            "renderer": false,
        });
        match &d.id {
            BindingPattern::BindingIdentifier(id) => m["name"] = json!(id.name.as_str()),
            pat => {
                let mut names = Vec::new();
                let mut rest = String::new();
                collect_names(pat, &mut names, &mut rest, true);
                m["isDestructuring"] = json!(true);
                m["target"] = self.binding(pat);
                m["pattern"] = json!(self.pattern_text(pat));
                m["names"] = json!(names);
                m["restName"] = json!(rest);
            }
        }
        node("VarDecl", m)
    }

    fn params(&self, params: &FormalParameters<'_>) -> Vec<Value> {
        let mut out: Vec<Value> = params
            .items
            .iter()
            .map(|fp| self.param(fp.span.start, &fp.pattern, fp.initializer.as_deref(), false))
            .collect();
        if let Some(r) = &params.rest {
            out.push(self.param(r.span.start, &r.rest.argument, None, true));
        }
        out
    }

    fn param(
        &self,
        start: u32,
        pat: &BindingPattern<'_>,
        init: Option<&Expression<'_>>,
        rest: bool,
    ) -> Value {
        let (pat, default) = match (pat, init) {
            (BindingPattern::AssignmentPattern(a), None) => (&a.left, Some(&a.right)),
            (p, d) => (p, d),
        };
        let (name, target, pattern) = match pat {
            BindingPattern::BindingIdentifier(id) => {
                (id.name.to_string(), Value::Null, String::new())
            }
            BindingPattern::ObjectPattern(_) => (
                "{...}".to_string(),
                self.binding(pat),
                self.pattern_text(pat),
            ),
            _ => (
                "[...]".to_string(),
                self.binding(pat),
                self.pattern_text(pat),
            ),
        };
        node(
            "Param",
            json!({
                "position": self.pos(start),
                "name": name,
                "default": default.map(|d| self.expr(d)),
                "isRest": rest,
                "target": target,
                "pattern": pattern,
            }),
        )
    }

    fn fn_decl(&self, f: &Function<'_>, default: bool) -> Value {
        let _ = default;
        node(
            "FnDecl",
            json!({
                "position": self.pos(f.span.start),
                "name": f.id.as_ref().map_or("", |i| i.name.as_str()),
                "params": self.params(&f.params),
                "body": self.fn_body(f.body.as_deref()),
                "async": f.r#async,
                "generator": f.generator,
                "export": false,
                "default": false,
                "tier": "",
                "renderer": false,
            }),
        )
    }

    fn class_decl(&self, c: &Class<'_>) -> Value {
        let mut members = Vec::new();
        for el in &c.body.body {
            if let Some(m) = self.class_member(el) {
                members.push(m);
            }
        }
        node(
            "ClassDecl",
            json!({
                "position": self.pos(c.span.start),
                "name": c.id.as_ref().map_or("", |i| i.name.as_str()),
                "superClass": c.heritage.as_ref().map(|h| self.expr(&h.expression)),
                "members": members,
                "tier": "",
            }),
        )
    }

    fn class_member(&self, el: &ClassElement<'_>) -> Option<Value> {
        let mut m = json!({
            "position": self.pos(el.span().start),
            "kindValue": 0,
            "name": "",
            "private": false,
            "static": false,
            "async": false,
            "generator": false,
            "computed": false,
            "keyExpr": null,
            "keyQuoted": false,
            "keyNumeric": false,
            "params": [],
            "body": [],
            "init": null,
        });
        let key = |m: &mut Value, key: &PropertyKey<'_>, computed: bool| {
            let k = self.prop_key(key, computed);
            m["name"] = json!(k.name);
            m["private"] = json!(k.private);
            m["computed"] = json!(computed);
            m["keyExpr"] = k.expr;
            m["keyQuoted"] = json!(k.quoted);
            m["keyNumeric"] = json!(k.numeric);
        };
        match el {
            ClassElement::MethodDefinition(md) => {
                md.value.body.as_ref()?;
                m["kindValue"] = json!(match md.kind {
                    MethodDefinitionKind::Constructor => 2,
                    MethodDefinitionKind::Method => 0,
                    MethodDefinitionKind::Get => 3,
                    MethodDefinitionKind::Set => 4,
                });
                key(&mut m, &md.key, md.key.is_computed());
                m["static"] = json!(md.r#static);
                m["async"] = json!(md.value.r#async);
                m["generator"] = json!(md.value.generator);
                m["params"] = json!(self.params(&md.value.params));
                m["body"] = json!(self.fn_body(md.value.body.as_deref()));
            }
            ClassElement::PropertyDefinition(pd) => {
                if pd.declare {
                    return None;
                }
                m["kindValue"] = json!(1);
                key(&mut m, &pd.key, pd.key.is_computed());
                m["static"] = json!(pd.r#static);
                m["init"] = pd.value.as_ref().map_or(Value::Null, |v| self.expr(v));
            }
            ClassElement::AccessorProperty(ap) => {
                m["kindValue"] = json!(6);
                key(&mut m, &ap.key, ap.key.is_computed());
                m["static"] = json!(ap.r#static);
                m["init"] = ap.value.as_ref().map_or(Value::Null, |v| self.expr(v));
            }
            ClassElement::StaticBlock(sb) => {
                m["kindValue"] = json!(5);
                m["static"] = json!(true);
                m["body"] = json!(self.stmts(&sb.body));
            }
            ClassElement::TSIndexSignature(_) => return None,
        }
        Some(node("ClassMember", m))
    }

    fn import_stmt(&self, i: &ImportDeclaration<'_>) -> Option<Value> {
        if i.import_kind.is_type() {
            return None;
        }
        let mut default = String::new();
        let mut namespace = String::new();
        let mut named = Vec::new();
        for s in i.specifiers.iter().flatten() {
            match s {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(d) => {
                    default = d.local.name.to_string()
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(n) => {
                    namespace = n.local.name.to_string()
                }
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    if s.import_kind.is_type() {
                        continue;
                    }
                    named.push(node(
                        "NamedImport",
                        json!({"local": s.local.name.as_str(), "remote": s.imported.name().as_str()}),
                    ));
                }
            }
        }
        Some(node(
            "ImportStmt",
            json!({
                "position": self.pos(i.span.start),
                "default": default,
                "named": named,
                "namespace": namespace,
                "source": self.text(i.source.span),
                "attributes": self.attributes(i.with_clause.as_deref()),
            }),
        ))
    }

    fn attributes(&self, w: Option<&WithClause<'_>>) -> Value {
        let list: Vec<Value> = w
            .map(|w| {
                w.with_entries
                    .iter()
                    .map(|a| {
                        let key = match &a.key {
                            ImportAttributeKey::Identifier(id) => id.name.to_string(),
                            ImportAttributeKey::StringLiteral(s) => str_value(s),
                        };
                        json!({"Key": key, "Value": str_value(&a.value)})
                    })
                    .collect()
            })
            .unwrap_or_default();
        Value::Array(list)
    }

    fn export_base(&self, start: u32) -> Value {
        json!({
            "position": self.pos(start),
            "declaration": null,
            "default": false,
            "local": "",
            "named": [],
            "starReexport": false,
            "namespace": "",
            "reexportSource": "",
            "reexportNamed": [],
            "attributes": [],
        })
    }

    fn export_named(&self, e: &ExportNamedDeclaration<'_>) -> Option<Value> {
        if e.export_kind.is_type() {
            return None;
        }
        let mut m = self.export_base(e.span.start);
        m["named"] = export_pairs(&e.specifiers);
        Some(node("ExportStmt", m))
    }

    fn export_from(&self, e: &ExportFromDeclaration<'_>) -> Option<Value> {
        if e.export_kind.is_type() {
            return None;
        }
        let mut m = self.export_base(e.span.start);
        m["reexportSource"] = json!(self.text(e.source.span));
        m["reexportNamed"] = export_pairs(&e.specifiers);
        m["local"] = export_locals(&e.specifiers);
        m["attributes"] = self.attributes(e.with_clause.as_deref());
        Some(node("ExportStmt", m))
    }

    fn export_decl(&self, e: &ExportDeclaration<'_>) -> Option<Value> {
        let mut m = self.export_base(e.span.start);
        m["declaration"] = match &e.declaration {
            Declaration::VariableDeclaration(v) => self.var_stmt(v),
            Declaration::FunctionDeclaration(f) if f.body.is_some() => self.fn_decl(f, false),
            Declaration::ClassDeclaration(c) if !c.declare => self.class_decl(c),
            _ => return None,
        };
        Some(node("ExportStmt", m))
    }

    fn export_default(&self, e: &ExportDefaultDeclaration<'_>) -> Option<Value> {
        let mut m = self.export_base(e.span.start);
        m["default"] = json!(true);
        match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                f.body.as_ref()?;
                m["declaration"] = self.fn_decl(f, true);
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                m["declaration"] = self.class_decl(c)
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => return None,
            other => {
                let expr = other.to_expression();
                match expr.without_parentheses() {
                    Expression::Identifier(id) => m["local"] = json!(id.name.as_str()),
                    _ => {
                        let v = self.expr(expr);
                        m["declaration"] =
                            node("ExprStmt", json!({"position": pos_of(&v), "expression": v}));
                    }
                }
            }
        }
        Some(node("ExportStmt", m))
    }

    // Patterns

    /// Go's pattern text: the pattern's tokens with types erased, without
    /// whitespace except between two word tokens.
    fn pattern_text(&self, pat: &BindingPattern<'_>) -> String {
        let mut out = String::new();
        self.write_pattern(pat, &mut out);
        out
    }

    fn write_pattern(&self, pat: &BindingPattern<'_>, out: &mut String) {
        match pat {
            BindingPattern::BindingIdentifier(id) => push_word(out, id.name.as_str()),
            BindingPattern::AssignmentPattern(a) => {
                self.write_pattern(&a.left, out);
                out.push('=');
                self.write_expr_text(&a.right, out);
            }
            BindingPattern::ArrayPattern(a) => {
                out.push('[');
                let mut first = true;
                for el in &a.elements {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    if let Some(el) = el.as_binding_pattern() {
                        self.write_pattern(el, out);
                    }
                }
                if let Some(r) = &a.rest {
                    if !first {
                        out.push(',');
                    }
                    out.push_str("...");
                    self.write_pattern(&r.argument, out);
                }
                out.push(']');
            }
            BindingPattern::ObjectPattern(o) => {
                out.push('{');
                let mut first = true;
                for p in &o.properties {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    if p.shorthand {
                        self.write_pattern(&p.value, out);
                        continue;
                    }
                    if p.key.is_computed() {
                        out.push('[');
                        if let Some(e) = p.key.as_expression() {
                            self.write_expr_text(e, out);
                        }
                        out.push(']');
                    } else {
                        push_word(out, self.text(p.key.span()));
                    }
                    out.push(':');
                    self.write_pattern(&p.value, out);
                }
                if let Some(r) = &o.rest {
                    if !first {
                        out.push(',');
                    }
                    out.push_str("...");
                    self.write_pattern(&r.argument, out);
                }
                out.push('}');
            }
        }
    }

    /// An expression inside a pattern, printed compactly.
    fn write_expr_text(&self, e: &Expression<'_>, out: &mut String) {
        if matches!(
            e,
            Expression::StringLiteral(_)
                | Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
                | Expression::Identifier(_)
        ) {
            push_word(out, self.text(e.span()));
            return;
        }
        let mut cg = oxc_codegen::Codegen::new().with_options(oxc_codegen::CodegenOptions {
            minify: true,
            ..oxc_codegen::CodegenOptions::default()
        });
        cg.print_expression(e);
        push_word(out, &cg.into_source_text());
    }

    /// A binding pattern as Go's assignment-target expression.
    fn binding(&self, pat: &BindingPattern<'_>) -> Value {
        match pat {
            BindingPattern::BindingIdentifier(id) => self.ident(id.name.as_str(), id.span.start),
            BindingPattern::AssignmentPattern(a) => {
                let left = self.binding(&a.left);
                node(
                    "BinaryExpr",
                    json!({"position": pos_of(&left), "left": left, "op": "=", "right": self.expr(&a.right)}),
                )
            }
            BindingPattern::ArrayPattern(a) => {
                let mut els: Vec<Value> = a
                    .elements
                    .iter()
                    .map(|e| {
                        e.as_binding_pattern()
                            .map_or(Value::Null, |e| self.binding(e))
                    })
                    .collect();
                if let Some(r) = &a.rest {
                    els.push(node(
                        "UnaryExpr",
                        json!({"position": self.pos(r.span.start), "op": "...", "arg": self.binding(&r.argument), "postfix": false}),
                    ));
                }
                node(
                    "ArrayExpr",
                    json!({"position": self.pos(a.span.start), "elements": els, "ref": null}),
                )
            }
            BindingPattern::ObjectPattern(o) => {
                let mut props: Vec<Value> = o
                    .properties
                    .iter()
                    .map(|p| {
                        let computed = p.key.is_computed();
                        let k = self.prop_key(&p.key, computed);
                        let value = match (&p.value, p.shorthand) {
                            (BindingPattern::AssignmentPattern(a), true) => {
                                let id = self.binding(&a.left);
                                node(
                                    "BinaryExpr",
                                    json!({"position": pos_of(&id), "left": id, "op": "=", "right": self.expr(&a.right)}),
                                )
                            }
                            (v, _) => self.binding(v),
                        };
                        self.object_prop(k, value, p.shorthand, false, false, computed, false, false)
                    })
                    .collect();
                if let Some(r) = &o.rest {
                    let arg = self.binding(&r.argument);
                    props.push(self.object_prop(
                        PropKey::default(),
                        arg,
                        false,
                        true,
                        false,
                        false,
                        false,
                        false,
                    ));
                }
                node(
                    "ObjectExpr",
                    json!({"position": self.pos(o.span.start), "properties": props, "ref": null}),
                )
            }
        }
    }

    fn assign_target(&self, t: &AssignmentTarget<'_>) -> Value {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.ident(id.name.as_str(), id.span.start)
            }
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                let mut els: Vec<Value> = a
                    .elements
                    .iter()
                    .map(|e| {
                        e.as_assignment_target_maybe_default()
                            .map_or(Value::Null, |e| self.target_maybe_default(e))
                    })
                    .collect();
                if let Some(r) = &a.rest {
                    els.push(node(
                        "UnaryExpr",
                        json!({"position": self.pos(r.span.start), "op": "...", "arg": self.assign_target(&r.target), "postfix": false}),
                    ));
                }
                node(
                    "ArrayExpr",
                    json!({"position": self.pos(a.span.start), "elements": els, "ref": null}),
                )
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                let mut props: Vec<Value> = o
                    .properties
                    .iter()
                    .map(|p| match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(pi) => {
                            let id = self.ident(pi.binding.name.as_str(), pi.binding.span.start);
                            let value = match &pi.init {
                                Some(init) => node(
                                    "BinaryExpr",
                                    json!({"position": pos_of(&id), "left": id, "op": "=", "right": self.expr(init)}),
                                ),
                                None => id,
                            };
                            let k = PropKey { name: pi.binding.name.to_string(), ..PropKey::default() };
                            self.object_prop(k, value, true, false, false, false, false, false)
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                            let computed = pp.name.is_computed();
                            let k = self.prop_key(&pp.name, computed);
                            let value = self.target_maybe_default(&pp.binding);
                            self.object_prop(k, value, false, false, false, computed, false, false)
                        }
                    })
                    .collect();
                if let Some(r) = &o.rest {
                    let arg = self.assign_target(&r.target);
                    props.push(self.object_prop(
                        PropKey::default(),
                        arg,
                        false,
                        true,
                        false,
                        false,
                        false,
                        false,
                    ));
                }
                node(
                    "ObjectExpr",
                    json!({"position": self.pos(o.span.start), "properties": props, "ref": null}),
                )
            }
            other => match other.as_simple_assignment_target() {
                Some(s) => self.simple_target(s),
                None => Value::Null,
            },
        }
    }

    fn simple_target(&self, s: &SimpleAssignmentTarget<'_>) -> Value {
        match s {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.ident(id.name.as_str(), id.span.start)
            }
            SimpleAssignmentTarget::TSAsExpression(e) => {
                self.ts_as(&e.expression, &e.type_annotation)
            }
            SimpleAssignmentTarget::TSSatisfiesExpression(e) => self.expr(&e.expression),
            SimpleAssignmentTarget::TSNonNullExpression(e) => {
                let inner = self.expr(&e.expression);
                node(
                    "TypeAssertion",
                    json!({"position": pos_of(&inner), "expr": inner, "typeRef": ""}),
                )
            }
            SimpleAssignmentTarget::TSTypeAssertion(e) => self.angle_assertion(e),
            other => match other.as_member_expression() {
                Some(m) => self.member(m),
                None => Value::Null,
            },
        }
    }

    fn target_maybe_default(&self, t: &AssignmentTargetMaybeDefault<'_>) -> Value {
        match t {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                let left = self.assign_target(&d.binding);
                node(
                    "BinaryExpr",
                    json!({"position": pos_of(&left), "left": left, "op": "=", "right": self.expr(&d.init)}),
                )
            }
            other => match other.as_assignment_target() {
                Some(t) => self.assign_target(t),
                None => Value::Null,
            },
        }
    }

    // Expressions

    fn prop_key(&self, key: &PropertyKey<'_>, computed: bool) -> PropKey {
        let mut k = PropKey::default();
        if computed {
            if let Some(e) = key.as_expression() {
                k.expr = self.expr(e);
                if let Expression::Identifier(id) = e {
                    k.name = id.name.to_string();
                }
            }
            return k;
        }
        match key {
            PropertyKey::StaticIdentifier(id) => k.name = id.name.to_string(),
            PropertyKey::PrivateIdentifier(id) => {
                k.name = format!("#{}", id.name);
                k.private = true;
            }
            PropertyKey::StaticStringLiteral(s) => {
                k.name = str_value(s);
                k.quoted = true;
            }
            PropertyKey::StaticNumericLiteral(n) => {
                k.name = self.text(n.span).to_string();
                k.numeric = true;
            }
            other => k.name = self.text(other.span()).to_string(),
        }
        k
    }

    #[allow(clippy::too_many_arguments)]
    fn object_prop(
        &self,
        key: PropKey,
        value: Value,
        shorthand: bool,
        spread: bool,
        method: bool,
        computed: bool,
        getter: bool,
        setter: bool,
    ) -> Value {
        node(
            "ObjectProp",
            json!({
                "key": key.name,
                "value": value,
                "shorthand": shorthand,
                "spread": spread,
                "method": method,
                "computed": computed,
                "keyExpr": key.expr,
                "getter": getter,
                "setter": setter,
                "keyQuoted": key.quoted,
                "keyNumeric": key.numeric,
            }),
        )
    }

    fn function_expr(&self, f: &Function<'_>, start: u32) -> Value {
        node(
            "ArrowFn",
            json!({
                "position": self.pos(start),
                "params": self.params(&f.params),
                "body": self.fn_body(f.body.as_deref()),
                "expression": false,
                "async": f.r#async,
                "function": true,
                "generator": f.generator,
                "name": f.id.as_ref().map_or("", |i| i.name.as_str()),
            }),
        )
    }

    fn arrow(&self, a: &ArrowFunctionExpression<'_>) -> Value {
        let concise = a.is_expression();
        let body = if concise {
            let e = a.get_expression().map(|e| self.expr(e));
            match e {
                Some(e) => vec![node(
                    "ReturnStmt",
                    json!({"position": pos_of(&e), "value": e}),
                )],
                None => Vec::new(),
            }
        } else {
            self.fn_body(a.get_function_body())
        };
        node(
            "ArrowFn",
            json!({
                "position": self.pos(a.span.start),
                "params": self.params(&a.params),
                "body": body,
                "expression": concise,
                "async": a.r#async,
                "function": false,
                "generator": false,
                "name": "",
            }),
        )
    }

    fn member(&self, m: &MemberExpression<'_>) -> Value {
        match m {
            MemberExpression::StaticMemberExpression(s) => {
                let obj = self.expr(&s.object);
                node(
                    "MemberExpr",
                    json!({
                        "position": pos_of(&obj),
                        "object": obj,
                        "property": self.ident(s.property.name.as_str(), s.property.span.start),
                        "computed": false,
                        "optional": s.optional,
                    }),
                )
            }
            MemberExpression::ComputedMemberExpression(c) => {
                let obj = self.expr(&c.object);
                node(
                    "MemberExpr",
                    json!({
                        "position": pos_of(&obj),
                        "object": obj,
                        "property": self.expr(&c.expression),
                        "computed": true,
                        "optional": c.optional,
                    }),
                )
            }
            MemberExpression::PrivateFieldExpression(p) => {
                let obj = self.expr(&p.object);
                node(
                    "MemberExpr",
                    json!({
                        "position": pos_of(&obj),
                        "object": obj,
                        "property": self.ident(&format!("#{}", p.field.name), p.field.span.start),
                        "computed": false,
                        "optional": p.optional,
                    }),
                )
            }
        }
    }

    fn call(&self, c: &CallExpression<'_>) -> Value {
        let callee = self.expr(&c.callee);
        node(
            "CallExpr",
            json!({
                "position": pos_of(&callee),
                "callee": callee,
                "args": self.args(&c.arguments),
                "optional": c.optional,
            }),
        )
    }

    fn args(&self, args: &[Argument<'_>]) -> Vec<Value> {
        args.iter()
            .map(|a| match a {
                Argument::SpreadElement(s) => self.spread(s),
                other => self.expr(other.to_expression()),
            })
            .collect()
    }

    fn spread(&self, s: &SpreadElement<'_>) -> Value {
        node(
            "UnaryExpr",
            json!({"position": self.pos(s.span.start), "op": "...", "arg": self.expr(&s.argument), "postfix": false}),
        )
    }

    fn ts_as(&self, inner: &Expression<'_>, ty: &TSType<'_>) -> Value {
        let e = self.expr(inner);
        node(
            "TypeAssertion",
            json!({"position": pos_of(&e), "expr": e, "typeRef": type_ref(ty, self.src)}),
        )
    }

    fn angle_assertion(&self, a: &TSTypeAssertion<'_>) -> Value {
        node(
            "TypeAssertion",
            json!({
                "position": self.pos(a.span.start),
                "expr": self.expr(&a.expression),
                "typeRef": type_ref(&a.type_annotation, self.src),
            }),
        )
    }

    fn binary(&self, left: Value, op: &str, right: Value) -> Value {
        node(
            "BinaryExpr",
            json!({"position": pos_of(&left), "left": left, "op": op, "right": right}),
        )
    }

    fn template(&self, t: &TemplateLiteral<'_>) -> Value {
        let parts: Vec<Value> = t.expressions.iter().map(|e| self.expr(e)).collect();
        let raw: Vec<&str> = t.quasis.iter().map(|q| q.value.raw.as_str()).collect();
        node(
            "TemplateExpr",
            json!({"position": self.pos(t.span.start), "parts": parts, "raw": raw}),
        )
    }

    fn expr(&self, e: &Expression<'_>) -> Value {
        let p = |off: u32| self.pos(off);
        match e {
            Expression::Identifier(id) => {
                if id.name == "undefined" {
                    lit(NULL_LIT, "undefined", p(id.span.start))
                } else {
                    self.ident(id.name.as_str(), id.span.start)
                }
            }
            Expression::StringLiteral(s) => lit(STRING_LIT, &str_value(s), p(s.span.start)),
            Expression::NumericLiteral(n) => lit(NUMBER_LIT, self.text(n.span), p(n.span.start)),
            Expression::BigIntLiteral(n) => lit(NUMBER_LIT, self.text(n.span), p(n.span.start)),
            Expression::BooleanLiteral(b) => lit(
                BOOL_LIT,
                if b.value { "true" } else { "false" },
                p(b.span.start),
            ),
            Expression::NullLiteral(n) => lit(NULL_LIT, "null", p(n.span.start)),
            Expression::RegExpLiteral(r) => lit(REGEXP_LIT, self.text(r.span), p(r.span.start)),
            Expression::TemplateLiteral(t) => self.template(t),
            Expression::TaggedTemplateExpression(t) => {
                let tag = self.expr(&t.tag);
                node(
                    "TaggedTemplateExpr",
                    json!({"position": pos_of(&tag), "tag": tag, "quasi": self.template(&t.quasi)}),
                )
            }
            Expression::ThisExpression(t) => node("ThisExpr", json!({"position": p(t.span.start)})),
            Expression::Super(s) => self.ident("super", s.span.start),
            Expression::ArrayExpression(a) => {
                let els: Vec<Value> = a
                    .elements
                    .iter()
                    .map(|el| match el {
                        ArrayExpressionElement::SpreadElement(s) => self.spread(s),
                        ArrayExpressionElement::Elision(_) => Value::Null,
                        other => self.expr(other.to_expression()),
                    })
                    .collect();
                node(
                    "ArrayExpr",
                    json!({"position": p(a.span.start), "elements": els, "ref": null}),
                )
            }
            Expression::ObjectExpression(o) => {
                let props: Vec<Value> = o
                    .properties
                    .iter()
                    .map(|pk| match pk {
                        ObjectPropertyKind::SpreadProperty(s) => {
                            let arg = self.expr(&s.argument);
                            self.object_prop(
                                PropKey::default(),
                                arg,
                                false,
                                true,
                                false,
                                false,
                                false,
                                false,
                            )
                        }
                        ObjectPropertyKind::ObjectProperty(op) => {
                            let computed = op.key.is_computed();
                            let k = self.prop_key(&op.key, computed);
                            let value = self.expr(&op.value);
                            self.object_prop(
                                k,
                                value,
                                op.shorthand,
                                false,
                                false,
                                computed,
                                false,
                                false,
                            )
                        }
                        ObjectPropertyKind::MethodProperty(mp) => {
                            let computed = mp.key.is_computed();
                            let k = self.prop_key(&mp.key, computed);
                            let getter = mp.kind == ObjectMethodKind::Get;
                            let setter = mp.kind == ObjectMethodKind::Set;
                            let value = self.function_expr(&mp.value, mp.span.start);
                            self.object_prop(k, value, false, false, true, computed, getter, setter)
                        }
                    })
                    .collect();
                node(
                    "ObjectExpr",
                    json!({"position": p(o.span.start), "properties": props, "ref": null}),
                )
            }
            Expression::FunctionExpression(f) => self.function_expr(f, f.span.start),
            Expression::ArrowFunctionExpression(a) => self.arrow(a),
            Expression::ClassExpression(c) => node(
                "ClassExpr",
                json!({"position": p(c.span.start), "class": self.class_decl(c)}),
            ),
            Expression::CallExpression(c) => self.call(c),
            Expression::NewExpression(n) => node(
                "NewExpr",
                json!({"position": p(n.span.start), "callee": self.expr(&n.callee), "args": self.args(&n.arguments)}),
            ),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => self.call(call),
                ChainElement::TSNonNullExpression(n) => {
                    let inner = self.expr(&n.expression);
                    node(
                        "TypeAssertion",
                        json!({"position": pos_of(&inner), "expr": inner, "typeRef": ""}),
                    )
                }
                other => match other.as_member_expression() {
                    Some(m) => self.member(m),
                    None => Value::Null,
                },
            },
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => match e.as_member_expression() {
                Some(m) => self.member(m),
                None => Value::Null,
            },
            Expression::BinaryExpression(b) => {
                let l = self.expr(&b.left);
                self.binary(l, b.operator.as_str(), self.expr(&b.right))
            }
            Expression::LogicalExpression(b) => {
                let l = self.expr(&b.left);
                self.binary(l, b.operator.as_str(), self.expr(&b.right))
            }
            Expression::AssignmentExpression(a) => {
                let l = self.assign_target(&a.left);
                self.binary(l, a.operator.as_str(), self.expr(&a.right))
            }
            Expression::SequenceExpression(s) => {
                let mut it = s.expressions.iter();
                let mut acc = it.next().map(|e| self.expr(e)).unwrap_or(Value::Null);
                for e in it {
                    acc = self.binary(acc, ",", self.expr(e));
                }
                acc
            }
            Expression::UnaryExpression(u) => node(
                "UnaryExpr",
                json!({"position": p(u.span.start), "op": u.operator.as_str(), "arg": self.expr(&u.argument), "postfix": false}),
            ),
            Expression::UpdateExpression(u) => {
                let arg = self.simple_target(&u.argument);
                let position = if u.prefix {
                    p(u.span.start)
                } else {
                    pos_of(&arg)
                };
                node(
                    "UnaryExpr",
                    json!({"position": position, "op": u.operator.as_str(), "arg": arg, "postfix": !u.prefix}),
                )
            }
            Expression::ConditionalExpression(c) => {
                let test = self.expr(&c.test);
                node(
                    "ConditionalExpr",
                    json!({
                        "position": pos_of(&test),
                        "test": test,
                        "consequent": self.expr(&c.consequent),
                        "alternate": self.expr(&c.alternate),
                    }),
                )
            }
            Expression::AwaitExpression(a) => node(
                "AwaitExpr",
                json!({"position": p(a.span.start), "arg": self.expr(&a.argument)}),
            ),
            Expression::YieldExpression(y) => node(
                "UnaryExpr",
                json!({
                    "position": p(y.span.start),
                    "op": if y.delegate { "yield*" } else { "yield" },
                    "arg": y.argument.as_ref().map(|a| self.expr(a)),
                    "postfix": false,
                }),
            ),
            Expression::ImportExpression(i) => node(
                "DynamicImport",
                json!({
                    "position": p(i.span.start),
                    "arg": self.expr(&i.source),
                    "options": i.options.as_ref().map(|o| self.expr(o)),
                }),
            ),
            Expression::ImportMeta(m) => {
                node("ImportMetaExpr", json!({"position": p(m.span.start)}))
            }
            Expression::NewTarget(m) => node(
                "MetaProperty",
                json!({"position": p(m.span.start), "meta": "new", "property": "target"}),
            ),
            Expression::ParenthesizedExpression(pe) => self.expr(&pe.expression),
            Expression::TSAsExpression(a) => self.ts_as(&a.expression, &a.type_annotation),
            Expression::TSSatisfiesExpression(s) => self.expr(&s.expression),
            Expression::TSNonNullExpression(n) => {
                let inner = self.expr(&n.expression);
                node(
                    "TypeAssertion",
                    json!({"position": pos_of(&inner), "expr": inner, "typeRef": ""}),
                )
            }
            Expression::TSTypeAssertion(a) => self.angle_assertion(a),
            Expression::TSInstantiationExpression(i) => self.expr(&i.expression),
            Expression::JSXElement(el) => self.jsx_element(el),
            Expression::JSXFragment(f) => self.jsx_fragment(f),
            Expression::PrivateInExpression(pi) => {
                let l = self.ident(&format!("#{}", pi.left.name), pi.left.span.start);
                self.binary(l, "in", self.expr(&pi.right))
            }
            Expression::V8IntrinsicExpression(_) => Value::Null,
        }
    }

    // JSX

    fn jsx_name(&self, n: &JSXElementName<'_>) -> String {
        self.text(n.span()).to_string()
    }

    fn jsx_element(&self, el: &JSXElement<'_>) -> Value {
        let o = &el.opening_element;
        let attrs: Vec<Value> = o.attributes.iter().map(|a| self.jsx_attr(a)).collect();
        let opening = node(
            "JSXOpening",
            json!({
                "name": self.jsx_name(&o.name),
                "attributes": attrs,
                "selfClosing": el.closing_element.is_none(),
                "nameEnd": o.name.span().end,
                "end": o.span.end,
            }),
        );
        let closing = el.closing_element.as_ref().map(|c| {
            node(
                "JSXClosing",
                json!({"name": self.jsx_name(&c.name), "offset": c.span.start}),
            )
        });
        node(
            "JSXElement",
            json!({
                "position": self.pos(el.span.start),
                "opening": opening,
                "children": self.jsx_children(&el.children),
                "closing": closing,
                "end": el.span.end,
                "src": "",
            }),
        )
    }

    fn jsx_fragment(&self, f: &JSXFragment<'_>) -> Value {
        node(
            "JSXFragment",
            json!({
                "position": self.pos(f.span.start),
                "children": self.jsx_children(&f.children),
                "end": f.span.end,
                "key": null,
            }),
        )
    }

    fn jsx_children(&self, children: &[JSXChild<'_>]) -> Vec<Value> {
        let mut out = Vec::new();
        for c in children {
            match c {
                JSXChild::Text(t) => {
                    let value = normalize_jsx_text(&decode_entities(self.text(t.span)));
                    if value.is_empty() {
                        continue;
                    }
                    out.push(node(
                        "JSXText",
                        json!({"value": value, "start": t.span.start, "end": t.span.end}),
                    ));
                }
                JSXChild::Element(el) => {
                    out.push(node(
                        "JSXElementChild",
                        json!({"element": self.jsx_element(el)}),
                    ));
                }
                JSXChild::Fragment(f) => {
                    out.push(node(
                        "JSXFragmentChild",
                        json!({"fragment": self.jsx_fragment(f)}),
                    ));
                }
                JSXChild::ExpressionContainer(ec) => {
                    let Some(e) = ec.expression.as_expression() else {
                        continue;
                    };
                    out.push(node(
                        "JSXExprContainer",
                        json!({"expression": self.expr(e), "start": ec.span.start, "end": ec.span.end}),
                    ));
                }
                JSXChild::Spread(s) => {
                    out.push(node(
                        "JSXExprContainer",
                        json!({
                            "expression": node("UnaryExpr", json!({
                                "position": self.pos(s.span.start + 1),
                                "op": "...",
                                "arg": self.expr(&s.expression),
                                "postfix": false,
                            })),
                            "start": s.span.start,
                            "end": s.span.end,
                        }),
                    ));
                }
            }
        }
        out
    }

    fn jsx_attr(&self, a: &JSXAttributeItem<'_>) -> Value {
        match a {
            JSXAttributeItem::SpreadAttribute(s) => node(
                "JSXAttr",
                json!({
                    "position": self.pos(s.span.start),
                    "name": "",
                    "value": self.expr(&s.argument),
                    "spread": true,
                    "end": s.span.end,
                }),
            ),
            JSXAttributeItem::Attribute(at) => {
                let name = self.text(at.name.span()).to_string();
                let start = at.span.start;
                let value = match &at.value {
                    None => lit(BOOL_LIT, "true", self.pos(start)),
                    Some(JSXAttributeValue::StringLiteral(s)) => {
                        lit(STRING_LIT, &str_value(s), self.pos(s.span.start))
                    }
                    Some(JSXAttributeValue::ExpressionContainer(ec)) => {
                        match ec.expression.as_expression() {
                            Some(e) => self.expr(e),
                            None => lit(NULL_LIT, "undefined", zero_pos()),
                        }
                    }
                    Some(JSXAttributeValue::Element(el)) => self.jsx_element(el),
                    Some(JSXAttributeValue::Fragment(f)) => self.jsx_fragment(f),
                };
                node(
                    "JSXAttr",
                    json!({
                        "position": self.pos(start),
                        "name": name,
                        "value": value,
                        "spread": false,
                        "end": at.span.end,
                    }),
                )
            }
        }
    }
}

#[derive(Default)]
struct PropKey {
    name: String,
    expr: Value,
    private: bool,
    quoted: bool,
    numeric: bool,
}

fn push_word(out: &mut String, w: &str) {
    let ends_word = out.as_bytes().last().is_some_and(|b| is_word_byte(*b));
    if ends_word && w.as_bytes().first().is_some_and(|b| is_word_byte(*b)) {
        out.push(' ');
    }
    out.push_str(w);
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

fn var_kind(k: VariableDeclarationKind) -> u8 {
    match k {
        VariableDeclarationKind::Const => 0,
        VariableDeclarationKind::Let => 1,
        VariableDeclarationKind::Var => 2,
        VariableDeclarationKind::Using => 3,
        VariableDeclarationKind::AwaitUsing => 4,
    }
}

fn var_keyword(k: VariableDeclarationKind) -> &'static str {
    match k {
        VariableDeclarationKind::Const => "const",
        VariableDeclarationKind::Let => "let",
        VariableDeclarationKind::Var => "var",
        VariableDeclarationKind::Using => "using",
        VariableDeclarationKind::AwaitUsing => "await using",
    }
}

/// Go's TypeAssertion typeRef: the first word of the type, or `const`.
fn type_ref(ty: &TSType<'_>, src: &str) -> String {
    let text = &src[ty.span().start as usize..ty.span().end as usize];
    let word: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    word
}

/// The bound names of a destructuring pattern, in source order; the rest
/// element of the top-level pattern is reported separately.
fn collect_names(pat: &BindingPattern<'_>, names: &mut Vec<String>, rest: &mut String, top: bool) {
    match pat {
        BindingPattern::BindingIdentifier(id) => names.push(id.name.to_string()),
        BindingPattern::AssignmentPattern(a) => collect_names(&a.left, names, rest, false),
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().filter_map(|e| e.as_binding_pattern()) {
                collect_names(el, names, rest, false);
            }
            if let Some(r) = &a.rest {
                collect_rest(&r.argument, names, rest, top);
            }
        }
        BindingPattern::ObjectPattern(o) => {
            for p in &o.properties {
                collect_names(&p.value, names, rest, false);
            }
            if let Some(r) = &o.rest {
                collect_rest(&r.argument, names, rest, top);
            }
        }
    }
}

fn collect_rest(arg: &BindingPattern<'_>, names: &mut Vec<String>, rest: &mut String, top: bool) {
    match arg {
        BindingPattern::BindingIdentifier(id) if top => {
            *rest = id.name.to_string();
            names.push(id.name.to_string());
        }
        other => collect_names(other, names, rest, false),
    }
}

fn str_value(s: &StringLiteral<'_>) -> String {
    s.value
        .as_str()
        .map_or_else(|| s.value.display().to_string(), str::to_string)
}

fn export_pairs(specs: &[ExportSpecifier<'_>]) -> Value {
    specs
        .iter()
        .filter(|s| !s.export_kind.is_type())
        .map(|s| json!({"Local": s.local.name().as_str(), "Remote": s.exported.name().as_str()}))
        .collect()
}

/// Decodes JSX character references as Go's parser does; unknown references
/// stay as written.
fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let decoded = after.find(';').and_then(|semi| {
            let word = &after[..semi];
            if word.contains('&') {
                return None;
            }
            oxc_syntax::xml_entities::decode_entity(word)
                .and_then(|c| c.to_char())
                .map(|c| (c, semi))
        });
        match decoded {
            Some((c, semi)) => {
                out.push(c);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Go's JSX text whitespace rule (Babel's cleanJSXElementLiteralChild):
/// whitespace runs that span newlines are trimmed at line boundaries and
/// lines are joined with one space; tabs become spaces.
fn normalize_jsx_text(text: &str) -> String {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&text[start..i]);
                start = i + 1;
            }
            b'\r' => {
                lines.push(&text[start..i]);
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    lines.push(&text[start..]);
    let last_non_empty = lines
        .iter()
        .rposition(|l| l.bytes().any(|b| b != b' ' && b != b'\t'))
        .unwrap_or(0);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let mut t = line.replace('\t', " ");
        if i != 0 {
            t = t.trim_start_matches(' ').to_string();
        }
        if i != lines.len() - 1 {
            t = t.trim_end_matches(' ').to_string();
        }
        if !t.is_empty() {
            out.push_str(&t);
            if i != last_non_empty {
                out.push(' ');
            }
        }
    }
    out
}

/// Go keeps a re-export list's local names joined by commas.
fn export_locals(specs: &[ExportSpecifier<'_>]) -> Value {
    let locals: Vec<String> = specs
        .iter()
        .filter(|s| !s.export_kind.is_type())
        .map(|s| s.local.name().to_string())
        .collect();
    Value::String(locals.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    fn doc(src: &str) -> Value {
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, src, SourceType::tsx()).parse();
        encode_program(&ret.program, src)
    }

    #[test]
    fn positions_are_go_lines_and_utf16_columns() {
        let idx = LineIndex::new("a\r\nb\u{1F600}c\rd");
        assert_eq!(idx.line_col(0), (1, 1));
        assert_eq!(idx.line_col(3), (2, 1));
        assert_eq!(idx.line_col(8), (2, 4));
        assert_eq!(idx.line_col(10), (3, 1));
    }

    #[test]
    fn encodes_imports_calls_and_jsx() {
        let d = doc(
            "import { type T, a } from \"m\";\nexport default function P() { return <div onClick={a}>x</div>; }\n",
        );
        let body = d["body"].as_array().unwrap();
        assert_eq!(body[0]["kind"], "ImportStmt");
        assert_eq!(body[0]["named"].as_array().unwrap().len(), 1);
        assert_eq!(body[0]["source"], "\"m\"");
        assert_eq!(body[1]["declaration"]["kind"], "FnDecl");
        let ret = &body[1]["declaration"]["body"][0]["value"];
        assert_eq!(ret["kind"], "JSXElement");
        assert_eq!(ret["opening"]["attributes"][0]["name"], "onClick");
        assert_eq!(ret["position"]["line"], 2);
    }

    /// KRATE_AST_DUMP=list:outdir writes the documents for a list of files,
    /// in the shape of the Go dumper, for comparison scripts.
    #[test]
    fn dump_for_comparison() {
        let Ok(spec) = std::env::var("KRATE_AST_DUMP") else {
            return;
        };
        let (list, out) = spec.split_once(':').unwrap();
        std::fs::create_dir_all(out).unwrap();
        for p in std::fs::read_to_string(list).unwrap().lines() {
            let Ok(src) = std::fs::read_to_string(p) else {
                continue;
            };
            let alloc = Allocator::default();
            let st = SourceType::from_path(p).unwrap_or_default();
            let st = if st.is_typescript() {
                SourceType::tsx()
            } else {
                st.with_jsx(true)
            };
            let ret = Parser::new(&alloc, &src, st).parse();
            let errors: Vec<String> = ret.diagnostics.iter().map(|e| e.to_string()).collect();
            let rec =
                json!({"path": p, "errors": errors, "doc": encode_program(&ret.program, &src)});
            let name = p.trim_start_matches('/').replace('/', "__") + ".json";
            std::fs::write(std::path::Path::new(out).join(name), rec.to_string()).unwrap();
        }
    }
}
