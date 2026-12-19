//! Prints Go's kind-tagged AST document ([`crate::astdoc`]) back to source
//! (Go's `internal/astprint`), so a plugin's edited document can be
//! compiled. The document erases TypeScript, so the output is the
//! program's runtime JavaScript and JSX. Callers reparse the output: a
//! document a plugin built by hand may still describe invalid code.

use serde_json::Value;

/// A node kind the printer does not know, or a required field missing.
pub type PrintError = String;

type Res<T = String> = Result<T, PrintError>;

/// Prints a `Program` document as source.
pub fn print_program(doc: &Value) -> Res {
    if kind(doc) != "Program" {
        return Err("the document is not a Program".into());
    }
    let mut p = Printer::default();
    p.stmts(list(doc, "body"), 0)?;
    Ok(p.out)
}

/// Prints one expression document as source.
pub fn print_expr(e: &Value) -> Res {
    Printer::default().expr(e, Prec::Lowest, 0)
}

/// Expression precedence, loosest first. A child whose level is below the
/// one its position needs is parenthesized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Prec {
    Lowest,
    Seq,
    Assign,
    Cond,
    Nullish,
    Or,
    And,
    BitOr,
    BitXor,
    BitAnd,
    Eq,
    Rel,
    Shift,
    Add,
    Mul,
    Exp,
    Unary,
    Postfix,
    Lhs,
    Primary,
}

impl Prec {
    /// The next tighter level (the right operand of a left-associative
    /// operator).
    fn tighter(self) -> Prec {
        use Prec::*;
        match self {
            Lowest => Seq,
            Seq => Assign,
            Assign => Cond,
            Cond => Nullish,
            Nullish => Or,
            Or => And,
            And => BitOr,
            BitOr => BitXor,
            BitXor => BitAnd,
            BitAnd => Eq,
            Eq => Rel,
            Rel => Shift,
            Shift => Add,
            Add => Mul,
            Mul => Exp,
            Exp => Unary,
            Unary => Postfix,
            Postfix => Lhs,
            Lhs | Primary => Primary,
        }
    }

    fn of_binary(op: &str) -> Prec {
        match op {
            "," => Prec::Seq,
            "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "**=" | "<<=" | ">>=" | ">>>=" | "&="
            | "|=" | "^=" | "&&=" | "||=" | "??=" => Prec::Assign,
            "??" => Prec::Nullish,
            "||" => Prec::Or,
            "&&" => Prec::And,
            "|" => Prec::BitOr,
            "^" => Prec::BitXor,
            "&" => Prec::BitAnd,
            "==" | "!=" | "===" | "!==" => Prec::Eq,
            "<" | ">" | "<=" | ">=" | "in" | "instanceof" => Prec::Rel,
            "<<" | ">>" | ">>>" => Prec::Shift,
            "+" | "-" => Prec::Add,
            "*" | "/" | "%" => Prec::Mul,
            "**" => Prec::Exp,
            _ => Prec::Lowest,
        }
    }

    fn of(e: &Value) -> Prec {
        match kind(e) {
            "BinaryExpr" => Prec::of_binary(text(e, "op")),
            "ConditionalExpr" => Prec::Cond,
            "ArrowFn" if flag(e, "function") => Prec::Primary,
            "ArrowFn" => Prec::Assign,
            "UnaryExpr" => match text(e, "op") {
                "yield" | "yield*" | "..." => Prec::Assign,
                _ if flag(e, "postfix") => Prec::Postfix,
                _ => Prec::Unary,
            },
            "AwaitExpr" => Prec::Unary,
            "TypeAssertion" => opt(e, "expr").map_or(Prec::Primary, Prec::of),
            "NewExpr" | "CallExpr" | "MemberExpr" | "TaggedTemplateExpr" | "DynamicImport" => {
                Prec::Lhs
            }
            _ => Prec::Primary,
        }
    }
}

// Document access. Absent fields read as empty, as Go's decoder leaves
// them at their zero values.

fn kind(v: &Value) -> &str {
    text(v, "kind")
}

fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn list<'v>(v: &'v Value, key: &str) -> &'v [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn opt<'v>(v: &'v Value, key: &str) -> Option<&'v Value> {
    v.get(key).filter(|x| !x.is_null())
}

fn req<'v>(v: &'v Value, key: &str) -> Res<&'v Value> {
    opt(v, key).ok_or_else(|| format!("{} has no {key}", kind(v)))
}

fn unknown(v: &Value) -> PrintError {
    match kind(v) {
        "" => "a node has no kind".into(),
        k => format!("unknown node kind {k:?}"),
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

#[derive(Default)]
struct Printer {
    out: String,
    /// Parenthesizes `in` (inside a for statement's head).
    no_in: bool,
}

impl Printer {
    fn line(&mut self, depth: usize, s: &str) {
        indent(&mut self.out, depth);
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn stmts(&mut self, list: &[Value], depth: usize) -> Res<()> {
        list.iter().try_for_each(|s| self.stmt(s, depth))
    }

    /// `{`, the statements one level in, and `}` at `depth`, without a
    /// trailing newline (function bodies inside expressions).
    fn body_text(stmts: &[Value], depth: usize) -> Res {
        if stmts.is_empty() {
            return Ok("{}".into());
        }
        let mut p = Printer::default();
        p.stmts(stmts, depth + 1)?;
        let mut s = format!("{{\n{}", p.out);
        indent(&mut s, depth);
        s.push('}');
        Ok(s)
    }

    /// `head {`, the body one level in, and `}`.
    fn braced(&mut self, depth: usize, head: &str, body: &[Value]) -> Res<()> {
        self.line(depth, &format!("{head} {{"));
        self.stmts(body, depth + 1)?;
        self.line(depth, "}");
        Ok(())
    }

    fn stmt(&mut self, s: &Value, depth: usize) -> Res<()> {
        if s.is_null() {
            return Ok(());
        }
        match kind(s) {
            "ImportStmt" => self.line(depth, &import_text(s)),
            "ExportStmt" => self.export(s, depth)?,
            "VarStmt" => {
                let decl = self.var_decl(s, depth)?;
                self.line(depth, &format!("{decl};"));
            }
            "FnDecl" => self.fn_decl(s, depth, "")?,
            "ClassDecl" => {
                let class = self.class_text(s, depth)?;
                self.line(depth, &class);
            }
            "ReturnStmt" => match opt(s, "value") {
                None => self.line(depth, "return;"),
                Some(v) => {
                    let v = self.expr(v, Prec::Lowest, depth)?;
                    self.line(depth, &format!("return {v};"));
                }
            },
            "ExprStmt" => {
                let e = self.expr_stmt(req(s, "expression")?, depth)?;
                self.line(depth, &format!("{e};"));
            }
            "IfStmt" => self.if_stmt(s, depth)?,
            "BlockStmt" => {
                self.line(depth, "{");
                self.stmts(list(s, "body"), depth + 1)?;
                self.line(depth, "}");
            }
            "ForStmt" => self.for_stmt(s, depth)?,
            "ForInStmt" => self.for_in_stmt(s, depth)?,
            "WhileStmt" => {
                let test = self.expr(req(s, "test")?, Prec::Lowest, depth)?;
                self.braced(depth, &format!("while ({test})"), list(s, "body"))?;
            }
            "DoWhileStmt" => {
                self.line(depth, "do {");
                self.stmts(list(s, "body"), depth + 1)?;
                let test = self.expr(req(s, "test")?, Prec::Lowest, depth)?;
                self.line(depth, &format!("}} while ({test});"));
            }
            "SwitchStmt" => {
                let d = self.expr(req(s, "discriminant")?, Prec::Lowest, depth)?;
                self.line(depth, &format!("switch ({d}) {{"));
                for c in list(s, "cases") {
                    match opt(c, "test") {
                        None => self.line(depth + 1, "default:"),
                        Some(t) => {
                            let t = self.expr(t, Prec::Lowest, depth + 1)?;
                            self.line(depth + 1, &format!("case {t}:"));
                        }
                    }
                    self.stmts(list(c, "body"), depth + 2)?;
                }
                self.line(depth, "}");
            }
            "TryStmt" => self.try_stmt(s, depth)?,
            "ThrowStmt" => {
                let v = self.expr(req(s, "value")?, Prec::Lowest, depth)?;
                self.line(depth, &format!("throw {v};"));
            }
            k @ ("BreakStmt" | "ContinueStmt") => {
                let word = if k == "BreakStmt" {
                    "break"
                } else {
                    "continue"
                };
                match text(s, "label") {
                    "" => self.line(depth, &format!("{word};")),
                    l => self.line(depth, &format!("{word} {l};")),
                }
            }
            "LabeledStmt" => {
                let mut inner = Printer::default();
                if let Some(b) = opt(s, "body") {
                    inner.stmt(b, depth)?;
                }
                let body = inner.out.trim_start_matches(' ');
                let body = if body.is_empty() { ";\n" } else { body };
                indent(&mut self.out, depth);
                self.out.push_str(text(s, "label"));
                self.out.push_str(": ");
                self.out.push_str(body);
            }
            "EmptyStmt" => self.line(depth, ";"),
            "WithStmt" => {
                let obj = self.expr(req(s, "object")?, Prec::Lowest, depth)?;
                self.braced(depth, &format!("with ({obj})"), list(s, "body"))?;
            }
            "DebuggerStmt" => self.line(depth, "debugger;"),
            _ => return Err(unknown(s)),
        }
        Ok(())
    }

    /// An expression statement, parenthesized when its first token would
    /// read as a declaration or a block.
    fn expr_stmt(&mut self, e: &Value, depth: usize) -> Res {
        let s = self.expr(e, Prec::Lowest, depth)?;
        let ambiguous = ["{", "function", "class", "async function", "let [", "let["]
            .iter()
            .any(|p| s.starts_with(p));
        Ok(if ambiguous { format!("({s})") } else { s })
    }

    fn fn_decl(&mut self, f: &Value, depth: usize, prefix: &str) -> Res<()> {
        let params = self.params(list(f, "params"), depth)?;
        let head = fn_head(flag(f, "async"), flag(f, "generator"), text(f, "name"));
        self.braced(depth, &format!("{prefix}{head}({params})"), list(f, "body"))
    }

    /// `class Name extends X { ... }` with members one level below
    /// `depth`; no newline after the closing brace.
    fn class_text(&mut self, c: &Value, depth: usize) -> Res {
        let mut s = String::from("class");
        let name = text(c, "name");
        if !name.is_empty() {
            s.push(' ');
            s.push_str(name);
        }
        if let Some(sup) = opt(c, "superClass") {
            s.push_str(" extends ");
            s.push_str(&self.expr(sup, Prec::Lhs, depth)?);
        }
        let members = list(c, "members");
        if members.is_empty() {
            s.push_str(" {}");
            return Ok(s);
        }
        let mut body = Printer::default();
        for m in members.iter().filter(|m| !m.is_null()) {
            body.class_member(m, depth + 1)?;
        }
        s.push_str(" {\n");
        s.push_str(&body.out);
        indent(&mut s, depth);
        s.push('}');
        Ok(s)
    }

    fn member_key(&mut self, m: &Value, depth: usize) -> Res {
        Ok(if flag(m, "computed") {
            format!("[{}]", self.expr(req(m, "keyExpr")?, Prec::Assign, depth)?)
        } else if flag(m, "keyQuoted") {
            quote(text(m, "name"))
        } else {
            text(m, "name").to_owned()
        })
    }

    fn class_member(&mut self, m: &Value, depth: usize) -> Res<()> {
        // Go's ClassMemberKind: method, field, constructor, getter,
        // setter, static block, accessor.
        let member_kind = m.get("kindValue").and_then(Value::as_u64).unwrap_or(0);
        let mut prefix = String::new();
        if flag(m, "static") {
            prefix.push_str("static ");
        }
        match member_kind {
            5 => return self.braced(depth, "static", list(m, "body")),
            1 | 6 => {
                if member_kind == 6 {
                    prefix.push_str("accessor ");
                }
                let mut s = prefix + &self.member_key(m, depth)?;
                if let Some(init) = opt(m, "init") {
                    s.push_str(" = ");
                    s.push_str(&self.expr(init, Prec::Assign, depth)?);
                }
                self.line(depth, &format!("{s};"));
                return Ok(());
            }
            3 => prefix.push_str("get "),
            4 => prefix.push_str("set "),
            _ => {
                if flag(m, "async") {
                    prefix.push_str("async ");
                }
                if flag(m, "generator") {
                    prefix.push('*');
                }
            }
        }
        let key = self.member_key(m, depth)?;
        let params = self.params(list(m, "params"), depth)?;
        let head = format!("{prefix}{key}({params})");
        if list(m, "body").is_empty() {
            self.line(depth, &format!("{head} {{}}"));
            return Ok(());
        }
        self.braced(depth, &head, list(m, "body"))
    }

    fn export(&mut self, e: &Value, depth: usize) -> Res<()> {
        let attrs = attributes_text(list(e, "attributes"));
        let source = text(e, "reexportSource");
        let local = text(e, "local");
        let decl = opt(e, "declaration");
        if flag(e, "starReexport") {
            let mut s = String::from("export *");
            let ns = text(e, "namespace");
            if !ns.is_empty() {
                s.push_str(" as ");
                s.push_str(&module_name(ns));
            }
            self.line(depth, &format!("{s} from {source}{attrs};"));
        } else if !source.is_empty() {
            let named = list(e, "reexportNamed");
            if !named.is_empty() || local.is_empty() {
                let specs = specifiers(named);
                self.line(depth, &format!("export {specs} from {source}{attrs};"));
            } else {
                self.line(
                    depth,
                    &format!("export {{ {local} }} from {source}{attrs};"),
                );
            }
        } else if flag(e, "default") {
            match decl {
                None if !local.is_empty() => self.line(depth, &format!("export default {local};")),
                None => return Err("a default export has no declaration".into()),
                Some(d) => match kind(d) {
                    "ExprStmt" => {
                        let mut s = self.expr(req(d, "expression")?, Prec::Assign, depth)?;
                        if ["function", "class", "async function"]
                            .iter()
                            .any(|p| s.starts_with(p))
                        {
                            s = format!("({s})");
                        }
                        self.line(depth, &format!("export default {s};"));
                    }
                    "FnDecl" => self.fn_decl(d, depth, "export default ")?,
                    "ClassDecl" => {
                        let class = self.class_text(d, depth)?;
                        self.line(depth, &format!("export default {class}"));
                    }
                    _ => self.stmt(d, depth)?,
                },
            }
        } else if let Some(d) = decl {
            match kind(d) {
                "FnDecl" => self.fn_decl(d, depth, "export ")?,
                "ClassDecl" => {
                    let class = self.class_text(d, depth)?;
                    self.line(depth, &format!("export {class}"));
                }
                "VarStmt" => {
                    let v = self.var_decl(d, depth)?;
                    self.line(depth, &format!("export {v};"));
                }
                "ExprStmt" => {
                    let v = self.expr(req(d, "expression")?, Prec::Lowest, depth)?;
                    self.line(depth, &format!("export {v};"));
                }
                _ => self.stmt(d, depth)?,
            }
        } else if !list(e, "named").is_empty() {
            let specs = specifiers(list(e, "named"));
            self.line(depth, &format!("export {specs};"));
        } else if !local.is_empty() {
            self.line(depth, &format!("export {{ {local} }};"));
        } else {
            self.line(depth, "export {};");
        }
        Ok(())
    }

    fn if_stmt(&mut self, s: &Value, depth: usize) -> Res<()> {
        let test = self.expr(req(s, "test")?, Prec::Lowest, depth)?;
        self.line(depth, &format!("if ({test}) {{"));
        self.stmts(list(s, "consequent"), depth + 1)?;
        let mut cur = s;
        // `else if` chains stay flat.
        while let [next] = list(cur, "alternate")
            && kind(next) == "IfStmt"
        {
            let test = self.expr(req(next, "test")?, Prec::Lowest, depth)?;
            self.line(depth, &format!("}} else if ({test}) {{"));
            self.stmts(list(next, "consequent"), depth + 1)?;
            cur = next;
        }
        let alt = list(cur, "alternate");
        if !alt.is_empty() {
            self.line(depth, "} else {");
            self.stmts(alt, depth + 1)?;
        }
        self.line(depth, "}");
        Ok(())
    }

    fn for_stmt(&mut self, s: &Value, depth: usize) -> Res<()> {
        self.no_in = true;
        let init = match opt(s, "init") {
            Some(v) if kind(v) == "VarStmt" => self.var_decl(v, depth),
            Some(v) if kind(v) == "ExprStmt" => self
                .expr(req(v, "expression")?, Prec::Lowest, depth)
                .map(|t| {
                    if t.starts_with("let") {
                        format!("({t})")
                    } else {
                        t
                    }
                }),
            _ => Ok(String::new()),
        };
        self.no_in = false;
        let init = init?;
        let test = match opt(s, "test") {
            Some(t) => self.expr(t, Prec::Lowest, depth)?,
            None => String::new(),
        };
        let update = match opt(s, "update") {
            Some(u) => self.expr(u, Prec::Lowest, depth)?,
            None => String::new(),
        };
        self.braced(
            depth,
            &format!("for ({init}; {test}; {update})"),
            list(s, "body"),
        )
    }

    fn for_in_stmt(&mut self, s: &Value, depth: usize) -> Res<()> {
        let of = flag(s, "isForOf");
        let right = req(s, "right")?;
        let right = if of {
            self.expr(right, Prec::Assign, depth)?
        } else {
            self.expr(right, Prec::Lowest, depth)?
        };
        let mut left = self.expr(req(s, "left")?, Prec::Lhs, depth)?;
        match text(s, "keyword") {
            "" if left.starts_with("let") || (of && left.starts_with("async")) => {
                left = format!("({left})");
            }
            "" => {}
            kw => left = format!("{kw} {left}"),
        }
        let head = if flag(s, "await") { "for await" } else { "for" };
        let op = if of { "of" } else { "in" };
        self.braced(
            depth,
            &format!("{head} ({left} {op} {right})"),
            list(s, "body"),
        )
    }

    fn try_stmt(&mut self, t: &Value, depth: usize) -> Res<()> {
        self.line(depth, "try {");
        self.stmts(list(t, "body"), depth + 1)?;
        let catch = opt(t, "catch");
        if let Some(c) = catch {
            if let Some(target) = opt(c, "paramTarget") {
                let p = self.expr(target, Prec::Assign, depth)?;
                self.line(depth, &format!("}} catch ({p}) {{"));
            } else if !text(c, "param").is_empty() {
                let p = text(c, "param");
                self.line(depth, &format!("}} catch ({p}) {{"));
            } else {
                self.line(depth, "} catch {");
            }
            self.stmts(list(c, "body"), depth + 1)?;
        }
        // An empty finally is printed only when the statement needs one.
        let finally = list(t, "finally");
        if !finally.is_empty() || catch.is_none() {
            self.line(depth, "} finally {");
            self.stmts(finally, depth + 1)?;
        }
        self.line(depth, "}");
        Ok(())
    }

    fn var_decl(&mut self, v: &Value, depth: usize) -> Res {
        let keyword = match v.get("variableKind").and_then(Value::as_u64) {
            Some(1) => "let",
            Some(2) => "var",
            Some(3) => "using",
            Some(4) => "await using",
            _ => "const",
        };
        let mut decls = Vec::new();
        for d in list(v, "decls") {
            let mut name = if let Some(t) = opt(d, "target") {
                self.expr(t, Prec::Assign, depth)?
            } else if flag(d, "isDestructuring") && !text(d, "pattern").is_empty() {
                text(d, "pattern").to_owned()
            } else {
                text(d, "name").to_owned()
            };
            if let Some(init) = opt(d, "init") {
                name.push_str(" = ");
                name.push_str(&self.expr(init, Prec::Assign, depth)?);
            }
            decls.push(name);
        }
        Ok(format!("{keyword} {}", decls.join(", ")))
    }

    fn params(&mut self, params: &[Value], depth: usize) -> Res {
        let mut out = Vec::with_capacity(params.len());
        for p in params.iter().filter(|p| !p.is_null()) {
            let mut s = if let Some(t) = opt(p, "target") {
                self.expr(t, Prec::Assign, depth)?
            } else if !text(p, "pattern").is_empty() {
                text(p, "pattern").to_owned()
            } else {
                text(p, "name").to_owned()
            };
            if flag(p, "isRest") {
                s.insert_str(0, "...");
            }
            if let Some(d) = opt(p, "default") {
                s.push_str(" = ");
                s.push_str(&self.expr(d, Prec::Assign, depth)?);
            }
            out.push(s);
        }
        Ok(out.join(", "))
    }

    // Expressions

    /// `e`, parenthesized when its precedence is below `min`. A null
    /// expression (an array hole) prints as nothing.
    fn expr(&mut self, e: &Value, min: Prec, depth: usize) -> Res {
        if e.is_null() {
            return Ok(String::new());
        }
        if kind(e) == "TypeAssertion" {
            return match opt(e, "expr") {
                Some(inner) => self.expr(inner, min, depth),
                None => Ok(String::new()),
            };
        }
        let s = self.expr_raw(e, depth)?;
        // A nested `a < b` is parenthesized so a later `>` cannot pair with
        // it into type arguments (`f(a < b, c > (d))`).
        let generic_like = kind(e) == "BinaryExpr" && text(e, "op") == "<" && min > Prec::Lowest;
        Ok(if Prec::of(e) < min || generic_like {
            format!("({s})")
        } else {
            s
        })
    }

    fn exprs(&mut self, list: &[Value], depth: usize) -> Res {
        let mut parts = Vec::with_capacity(list.len());
        for a in list {
            parts.push(self.expr(a, Prec::Assign, depth)?);
        }
        Ok(parts.join(", "))
    }

    fn expr_raw(&mut self, e: &Value, depth: usize) -> Res {
        Ok(match kind(e) {
            "Identifier" => text(e, "name").to_owned(),
            "Literal" => literal(e),
            "ThisExpr" => "this".into(),
            "ImportMetaExpr" => "import.meta".into(),
            "MetaProperty" => format!("{}.{}", text(e, "meta"), text(e, "property")),
            "AwaitExpr" => format!("await {}", self.expr(req(e, "arg")?, Prec::Unary, depth)?),
            "DynamicImport" => {
                let mut s = format!("import({}", self.expr(req(e, "arg")?, Prec::Assign, depth)?);
                if let Some(o) = opt(e, "options") {
                    s.push_str(", ");
                    s.push_str(&self.expr(o, Prec::Assign, depth)?);
                }
                s + ")"
            }
            "ParenExpr" => format!("({})", self.expr(req(e, "expr")?, Prec::Lowest, depth)?),
            "UnaryExpr" => self.unary(e, depth)?,
            "BinaryExpr" => self.binary(e, depth)?,
            "ConditionalExpr" => format!(
                "{} ? {} : {}",
                self.expr(req(e, "test")?, Prec::Nullish, depth)?,
                self.expr(req(e, "consequent")?, Prec::Assign, depth)?,
                self.expr(req(e, "alternate")?, Prec::Assign, depth)?
            ),
            "ArrowFn" => self.arrow(e, depth)?,
            "ObjectExpr" => self.object(e, depth)?,
            "ArrayExpr" => {
                let els = list(e, "elements");
                let mut s = self.exprs(els, depth)?;
                // A trailing hole needs its own comma: `[a, ,]` has length 2.
                if els.last().is_some_and(Value::is_null) {
                    s.push(',');
                }
                format!("[{s}]")
            }
            "TemplateExpr" => self.template(Some(e), depth)?,
            "TaggedTemplateExpr" => format!(
                "{}{}",
                self.expr(req(e, "tag")?, Prec::Lhs, depth)?,
                self.template(opt(e, "quasi"), depth)?
            ),
            "MemberExpr" => self.member(e, depth)?,
            "CallExpr" => {
                let callee = self.callee(req(e, "callee")?, depth)?;
                let args = self.exprs(list(e, "args"), depth)?;
                if flag(e, "optional") {
                    format!("{callee}?.({args})")
                } else {
                    format!("{callee}({args})")
                }
            }
            "NewExpr" => {
                let callee_doc = req(e, "callee")?;
                let mut callee = self.expr(callee_doc, Prec::Lhs, depth)?;
                if contains_call(callee_doc) {
                    callee = format!("({callee})");
                }
                format!("new {callee}({})", self.exprs(list(e, "args"), depth)?)
            }
            "ClassExpr" => match opt(e, "class") {
                Some(c) => self.class_text(c, depth)?,
                None => "class {}".into(),
            },
            "JSXElement" => self.jsx_element(e, depth)?,
            "JSXFragment" => self.jsx_fragment(e, depth)?,
            _ => return Err(unknown(e)),
        })
    }

    fn unary(&mut self, u: &Value, depth: usize) -> Res {
        let op = text(u, "op");
        match op {
            "..." => {
                return Ok(format!(
                    "...{}",
                    self.expr(req(u, "arg")?, Prec::Assign, depth)?
                ));
            }
            "yield" | "yield*" => {
                return Ok(match opt(u, "arg") {
                    None => op.to_owned(),
                    Some(a) => format!("{op} {}", self.expr(a, Prec::Assign, depth)?),
                });
            }
            _ => {}
        }
        if flag(u, "postfix") {
            return Ok(format!(
                "{}{op}",
                self.expr(req(u, "arg")?, Prec::Lhs, depth)?
            ));
        }
        let arg = self.expr(req(u, "arg")?, Prec::Unary, depth)?;
        Ok(match op {
            "typeof" | "void" | "delete" => format!("{op} {arg}"),
            // `- -x` and `+ +x` must not fuse into `--x`.
            "-" | "+" if arg.starts_with(op) => format!("{op} {arg}"),
            _ => format!("{op}{arg}"),
        })
    }

    fn binary(&mut self, b: &Value, depth: usize) -> Res {
        let op = text(b, "op");
        let prec = Prec::of_binary(op);
        let (l, r) = (req(b, "left")?, req(b, "right")?);
        let (left, right) = if prec == Prec::Assign {
            let left = if matches!(kind(l), "ObjectExpr" | "ArrayExpr") {
                self.expr_raw(l, depth)?
            } else {
                self.expr(l, Prec::Lhs, depth)?
            };
            (left, self.expr(r, Prec::Assign, depth)?)
        } else if op == "**" {
            let mut left = self.expr(l, Prec::Exp.tighter(), depth)?;
            // `-a ** b` is a syntax error: the base must be parenthesized.
            if matches!(kind(l), "UnaryExpr" | "AwaitExpr")
                && (!left.starts_with('(') || Prec::of(l) >= Prec::Exp.tighter())
            {
                left = format!("({})", self.expr_raw(l, depth)?);
            }
            (left, self.expr(r, Prec::Exp, depth)?)
        } else if op == "," {
            (
                self.expr(l, Prec::Seq, depth)?,
                self.expr(r, Prec::Assign, depth)?,
            )
        } else {
            let mut left = self.expr(l, prec, depth)?;
            let mut right = self.expr(r, prec.tighter(), depth)?;
            if op == "in" && self.no_in {
                return Ok(format!("({left} in {right})"));
            }
            // `??` cannot mix with unparenthesized `||` or `&&`.
            if matches!(op, "??" | "||" | "&&") {
                left = wrap_nullish_mix(op, l, left);
                right = wrap_nullish_mix(op, r, right);
            }
            (left, right)
        };
        Ok(format!("{left} {op} {right}"))
    }

    fn arrow(&mut self, a: &Value, depth: usize) -> Res {
        let params = self.params(list(a, "params"), depth)?;
        let body = list(a, "body");
        if flag(a, "function") {
            let head = fn_head(flag(a, "async"), flag(a, "generator"), text(a, "name"));
            return Ok(format!(
                "{head}({params}) {}",
                Self::body_text(body, depth)?
            ));
        }
        let params = if flag(a, "async") {
            format!("async ({params})")
        } else {
            format!("({params})")
        };
        if flag(a, "expression")
            && let [only] = body
            && let Some(value) = match kind(only) {
                "ExprStmt" => opt(only, "expression"),
                "ReturnStmt" => opt(only, "value"),
                _ => None,
            }
        {
            let mut v = self.expr(value, Prec::Assign, depth)?;
            if v.starts_with('{') {
                v = format!("({v})");
            }
            return Ok(format!("{params} => {v}"));
        }
        Ok(format!("{params} => {}", Self::body_text(body, depth)?))
    }

    fn prop_key(&mut self, p: &Value, depth: usize) -> Res {
        let key = text(p, "key");
        Ok(if flag(p, "computed") {
            format!("[{}]", self.expr(req(p, "keyExpr")?, Prec::Assign, depth)?)
        } else if flag(p, "keyQuoted") {
            quote(key)
        } else if flag(p, "keyNumeric") {
            key.to_owned()
        } else {
            module_name(key)
        })
    }

    fn object(&mut self, o: &Value, depth: usize) -> Res {
        let props = list(o, "properties");
        if props.is_empty() {
            return Ok("{}".into());
        }
        let mut parts = Vec::with_capacity(props.len());
        for p in props.iter().filter(|p| !p.is_null()) {
            let value = req(p, "value")?;
            if flag(p, "spread") {
                parts.push(format!("...{}", self.expr(value, Prec::Assign, depth)?));
                continue;
            }
            if flag(p, "shorthand") {
                parts.push(self.expr(value, Prec::Assign, depth)?);
                continue;
            }
            let key = self.prop_key(p, depth)?;
            if flag(p, "method") && kind(value) == "ArrowFn" {
                let prefix = if flag(p, "getter") {
                    "get ".to_owned()
                } else if flag(p, "setter") {
                    "set ".to_owned()
                } else {
                    let mut s = String::new();
                    if flag(value, "async") {
                        s.push_str("async ");
                    }
                    if flag(value, "generator") {
                        s.push('*');
                    }
                    s
                };
                let params = self.params(list(value, "params"), depth)?;
                // A concise arrow body becomes a return statement.
                let body = list(value, "body");
                let returned;
                let body = match body {
                    [only] if flag(value, "expression") && kind(only) == "ExprStmt" => {
                        returned = [serde_json::json!({
                            "kind": "ReturnStmt",
                            "value": only.get("expression").cloned().unwrap_or(Value::Null),
                        })];
                        &returned[..]
                    }
                    _ => body,
                };
                parts.push(format!(
                    "{prefix}{key}({params}) {}",
                    Self::body_text(body, depth)?
                ));
                continue;
            }
            parts.push(format!("{key}: {}", self.expr(value, Prec::Assign, depth)?));
        }
        Ok(format!("{{ {} }}", parts.join(", ")))
    }

    fn template(&mut self, t: Option<&Value>, depth: usize) -> Res {
        let Some(t) = t else {
            return Ok("``".into());
        };
        let raw = list(t, "raw");
        let parts = list(t, "parts");
        let mut s = String::from("`");
        for (i, r) in raw.iter().enumerate() {
            s.push_str(r.as_str().unwrap_or(""));
            if let Some(p) = parts.get(i) {
                s.push_str("${");
                s.push_str(&self.expr(p, Prec::Lowest, depth)?);
                s.push('}');
            }
        }
        for p in parts.iter().skip(raw.len()) {
            s.push_str("${");
            s.push_str(&self.expr(p, Prec::Lowest, depth)?);
            s.push('}');
        }
        s.push('`');
        Ok(s)
    }

    /// The callee of a call: a number needs no parentheses before `(`.
    fn callee(&mut self, e: &Value, depth: usize) -> Res {
        let e = strip_assertions(e);
        if kind(e) == "Literal" && literal_kind(e) == NUMBER_LIT {
            return Ok(text(e, "value").to_owned());
        }
        self.lhs_object(e, depth)
    }

    /// The object of a member access.
    fn lhs_object(&mut self, e: &Value, depth: usize) -> Res {
        let e = strip_assertions(e);
        let s = self.expr(e, Prec::Lhs, depth)?;
        let wrap = match kind(e) {
            // `1.toString()` would read `1.` as the number.
            "Literal" => literal_kind(e) == NUMBER_LIT && is_plain_integer(text(e, "value")),
            "ArrowFn" => flag(e, "function"),
            "ClassExpr" => true,
            _ => false,
        };
        Ok(if wrap { format!("({s})") } else { s })
    }

    fn member(&mut self, m: &Value, depth: usize) -> Res {
        let obj = self.lhs_object(req(m, "object")?, depth)?;
        let prop = req(m, "property")?;
        let optional = if flag(m, "optional") { "?." } else { "" };
        if flag(m, "computed") {
            let p = self.expr(prop, Prec::Lowest, depth)?;
            return Ok(format!("{obj}{optional}[{p}]"));
        }
        let p = if kind(prop) == "Identifier" {
            text(prop, "name").to_owned()
        } else {
            self.expr(prop, Prec::Primary, depth)?
        };
        let dot = if optional.is_empty() { "." } else { "?." };
        Ok(format!("{obj}{dot}{p}"))
    }

    // JSX

    fn jsx_element(&mut self, el: &Value, depth: usize) -> Res {
        let opening = req(el, "opening")?;
        let name = text(opening, "name");
        let mut s = format!("<{name}");
        for a in list(opening, "attributes").iter().filter(|a| !a.is_null()) {
            s.push(' ');
            s.push_str(&self.jsx_attr(a, depth)?);
        }
        if flag(opening, "selfClosing") {
            s.push_str(" />");
            return Ok(s);
        }
        s.push('>');
        for c in list(el, "children") {
            s.push_str(&self.jsx_child(c, depth)?);
        }
        s.push_str(&format!("</{name}>"));
        Ok(s)
    }

    fn jsx_fragment(&mut self, f: &Value, depth: usize) -> Res {
        let mut s = String::from("<>");
        for c in list(f, "children") {
            s.push_str(&self.jsx_child(c, depth)?);
        }
        s.push_str("</>");
        Ok(s)
    }

    fn jsx_child(&mut self, c: &Value, depth: usize) -> Res {
        Ok(match kind(c) {
            "JSXText" => jsx_text(text(c, "value")),
            "JSXExprContainer" => match opt(c, "expression") {
                None => "{}".into(),
                Some(e) => format!("{{{}}}", self.expr(e, Prec::Assign, depth)?),
            },
            "JSXElementChild" => self.jsx_element(req(c, "element")?, depth)?,
            "JSXFragmentChild" => self.jsx_fragment(req(c, "fragment")?, depth)?,
            // Elements and fragments placed directly in a child list.
            "JSXElement" => self.jsx_element(c, depth)?,
            "JSXFragment" => self.jsx_fragment(c, depth)?,
            _ => return Err(unknown(c)),
        })
    }

    fn jsx_attr(&mut self, a: &Value, depth: usize) -> Res {
        let name = text(a, "name");
        let value = opt(a, "value");
        if flag(a, "spread") {
            let v = self.expr(req(a, "value")?, Prec::Assign, depth)?;
            return Ok(format!("{{...{v}}}"));
        }
        let Some(value) = value else {
            return Ok(name.to_owned());
        };
        if name.is_empty() {
            return Ok(format!("{{{}}}", self.expr(value, Prec::Assign, depth)?));
        }
        match kind(value) {
            "Literal" => {
                let v = text(value, "value");
                // A bare attribute is a true literal at the attribute's own
                // position.
                if literal_kind(value) == BOOL_LIT
                    && v == "true"
                    && value.get("position") == a.get("position")
                {
                    return Ok(name.to_owned());
                }
                if literal_kind(value) == STRING_LIT && !v.contains('&') {
                    if !v.contains('"') {
                        return Ok(format!("{name}=\"{v}\""));
                    }
                    if !v.contains('\'') {
                        return Ok(format!("{name}='{v}'"));
                    }
                }
            }
            "JSXElement" | "JSXFragment" => {
                return Ok(format!(
                    "{name}={}",
                    self.expr(value, Prec::Primary, depth)?
                ));
            }
            _ => {}
        }
        Ok(format!(
            "{name}={{{}}}",
            self.expr(value, Prec::Assign, depth)?
        ))
    }
}

const STRING_LIT: u64 = 0;
const NUMBER_LIT: u64 = 1;
const BOOL_LIT: u64 = 2;
const NULL_LIT: u64 = 3;

fn literal_kind(l: &Value) -> u64 {
    l.get("literalKind").and_then(Value::as_u64).unwrap_or(0)
}

fn literal(l: &Value) -> String {
    let v = text(l, "value");
    match literal_kind(l) {
        STRING_LIT => quote(v),
        NULL_LIT if v.is_empty() => "null".into(),
        _ => v.to_owned(),
    }
}

fn strip_assertions(mut e: &Value) -> &Value {
    while kind(e) == "TypeAssertion"
        && let Some(inner) = opt(e, "expr")
    {
        e = inner;
    }
    e
}

/// Whether a `new` callee has a call or optional chain on its member
/// spine, which would change what `new` applies to.
fn contains_call(mut e: &Value) -> bool {
    loop {
        match kind(e) {
            "CallExpr" => return true,
            "MemberExpr" if flag(e, "optional") => return true,
            "MemberExpr" => e = opt(e, "object").unwrap_or(&Value::Null),
            "TaggedTemplateExpr" => e = opt(e, "tag").unwrap_or(&Value::Null),
            "TypeAssertion" => e = opt(e, "expr").unwrap_or(&Value::Null),
            _ => return false,
        }
    }
}

fn wrap_nullish_mix(op: &str, child: &Value, s: String) -> String {
    if kind(child) != "BinaryExpr"
        || (s.starts_with('(') && s.ends_with(')') && Prec::of(child) < Prec::of_binary(op))
    {
        return s;
    }
    let inner = text(child, "op");
    let mixed = (op == "??" && matches!(inner, "||" | "&&")) || (op != "??" && inner == "??");
    if mixed { format!("({s})") } else { s }
}

fn is_plain_integer(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit() || c == b'_')
}

fn fn_head(is_async: bool, generator: bool, name: &str) -> String {
    let mut s = String::new();
    if is_async {
        s.push_str("async ");
    }
    s.push_str("function");
    if generator {
        s.push('*');
    }
    if !name.is_empty() {
        s.push(' ');
        s.push_str(name);
    }
    s
}

fn import_text(i: &Value) -> String {
    let attrs = attributes_text(list(i, "attributes"));
    let source = text(i, "source");
    let mut parts = Vec::new();
    let (default, ns) = (text(i, "default"), text(i, "namespace"));
    if !default.is_empty() {
        parts.push(default.to_owned());
    }
    if !ns.is_empty() {
        parts.push(format!("* as {ns}"));
    }
    let named = list(i, "named");
    if !named.is_empty() {
        let names: Vec<String> = named
            .iter()
            .filter_map(|n| {
                let (local, remote) = (text(n, "local"), text(n, "remote"));
                if !remote.is_empty() && remote != local {
                    Some(format!("{} as {local}", module_name(remote)))
                } else {
                    (!local.is_empty()).then(|| local.to_owned())
                }
            })
            .collect();
        parts.push(format!("{{ {} }}", names.join(", ")));
    }
    if parts.is_empty() {
        format!("import {source}{attrs};")
    } else {
        format!("import {} from {source}{attrs};", parts.join(", "))
    }
}

/// `{ a, b as c }` from Go's NamedExport pairs.
fn specifiers(specs: &[Value]) -> String {
    if specs.is_empty() {
        return "{}".into();
    }
    let parts: Vec<String> = specs
        .iter()
        .map(|s| {
            let (local, remote) = (text(s, "Local"), text(s, "Remote"));
            if remote.is_empty() || remote == local {
                module_name(local)
            } else {
                format!("{} as {}", module_name(local), module_name(remote))
            }
        })
        .collect();
    format!("{{ {} }}", parts.join(", "))
}

fn attributes_text(attrs: &[Value]) -> String {
    if attrs.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = attrs
        .iter()
        .map(|a| {
            format!(
                "{}: {}",
                module_name(text(a, "Key")),
                quote(text(a, "Value"))
            )
        })
        .collect();
    format!(" with {{ {} }}", parts.join(", "))
}

/// A specifier or key name, quoted unless it is an identifier name.
fn module_name(s: &str) -> String {
    if oxc_syntax::identifier::is_identifier_name(s) {
        s.to_owned()
    } else {
        quote(s)
    }
}

/// A decoded JSX text child. Text with characters JSX treats specially,
/// or whitespace the JSX text rule would change, becomes a string.
fn jsx_text(s: &str) -> String {
    if s.contains(['{', '}', '<', '>', '&', '\n', '\r', '\t']) || s.contains("  ") {
        format!("{{{}}}", quote(s))
    } else {
        s.to_owned()
    }
}

/// A string value as a double-quoted literal.
fn quote(s: &str) -> String {
    let mut b = String::with_capacity(s.len() + 2);
    b.push('"');
    for c in s.chars() {
        match c {
            '\\' => b.push_str("\\\\"),
            '"' => b.push_str("\\\""),
            '\n' => b.push_str("\\n"),
            '\r' => b.push_str("\\r"),
            '\t' => b.push_str("\\t"),
            '\u{2028}' | '\u{2029}' => b.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                b.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => b.push(c),
        }
    }
    b.push('"');
    b
}

#[cfg(test)]
mod tests;
