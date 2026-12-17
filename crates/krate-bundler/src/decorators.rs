//! Standard decorators on public instance methods and fields.
//! Evaluate decorator expressions once, then apply them in reverse order.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

use crate::islands::apply_edits;

const APPLY: &str = r#"function $apply(target,name,kind,decorators,extra) {
  const field = kind === 'field';
  const init = [];
  let value = field ? undefined : target[name];
  for (let i=decorators.length-1;i>=0;i--) {
    let open = true;
    const access = { has: obj => name in obj, get: obj => obj[name] };
    if (field) access.set = (obj,v) => { obj[name]=v; };
    const decorate = decorators[i];
    const next = decorate(value,{ kind,name,static:false,private:false,access,
      addInitializer(fn) {
        if (!open || typeof fn !== 'function') throw new TypeError('Invalid decorator initializer');
        extra.push(fn);
      }
    });
    open = false;
    if (next === undefined) continue;
    if (typeof next !== 'function') throw new TypeError('Invalid decorator return value');
    if (field) init.unshift(next);
    else value = next;
  }
  if (!field) target[name] = value;
  return function(input) {
    for (const fn of init) input = fn.call(this,input);
    return input;
  };
}
"#;

pub fn lower(path: &str, source: &str) -> Option<String> {
    if !source.contains('@') {
        return None;
    }
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, source, SourceType::from_path(path).ok()?).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let mut prefix = "$decorate".to_owned();
    while source.contains(&prefix) {
        prefix.push('_');
    }
    let mut edits = Vec::new();
    for stmt in &parsed.program.body {
        let class = match stmt {
            Statement::ClassDeclaration(c) => c,
            Statement::ExportDeclaration(d) => {
                let Declaration::ClassDeclaration(c) = &d.declaration else {
                    continue;
                };
                c
            }
            Statement::ExportDefaultDeclaration(d) => {
                let ExportDefaultDeclarationKind::ClassDeclaration(c) = &d.declaration else {
                    continue;
                };
                c
            }
            _ => continue,
        };
        if !class.decorators.is_empty() || class.heritage.is_some() {
            continue;
        }
        let local = format!("{prefix}{}_", class.span.start);
        let mut before = String::new();
        let mut methods = String::new();
        let mut fields = String::new();
        let mut changes = Vec::new();
        for (i, el) in class.body.body.iter().enumerate() {
            let (decorators, key, field) = match el {
                ClassElement::MethodDefinition(m)
                    if !m.r#static && m.kind == MethodDefinitionKind::Method =>
                {
                    (&m.decorators, &m.key, None)
                }
                ClassElement::PropertyDefinition(p) if !p.r#static => {
                    (&p.decorators, &p.key, Some(p))
                }
                _ => continue,
            };
            if decorators.is_empty() {
                continue;
            }
            let PropertyKey::StaticIdentifier(id) = key else {
                continue;
            };
            let name = id.name.as_str();
            let mut list = Vec::new();
            for d in decorators {
                list.push(format!("({})", d.expression.span().source_text(source)));
                changes.push((d.span, String::new()));
            }
            let var = format!("{local}{i}");
            before.push_str(&format!("const {var} = [{}];\n", list.join(",")));
            if let Some(p) = field {
                before.push_str(&format!("let {var}Init; const {var}Extra = [];\n"));
                fields.push_str(&format!(
                    "{var}Init = {prefix}(this.prototype,{name:?},'field',{var},{var}Extra);\n"
                ));
                let init = p
                    .value
                    .as_ref()
                    .map_or("void 0", |v| v.span().source_text(source));
                let span = Span::new(key.span().start, p.span.end);
                changes.push((span,format!("{name} = {var}Init.call(this,({init})); #{var} = {var}Extra.forEach(fn => fn.call(this));")));
            } else {
                methods.push_str(&format!(
                    "{prefix}(this.prototype,{name:?},'method',{var},{local}Extra);\n"
                ));
            }
        }
        if changes.is_empty() {
            continue;
        }
        let mut initializers = String::new();
        if !methods.is_empty() {
            before.push_str(&format!("const {local}Extra = [];\n"));
            initializers = format!("#{local}Run = {local}Extra.forEach(fn => fn.call(this));");
        }
        edits.push((Span::empty(stmt.span().start), before));
        edits.push((
            Span::empty(class.body.span.start + 1),
            format!("static {{ {methods}{fields} }} {initializers}"),
        ));
        edits.extend(changes);
    }
    if edits.is_empty() {
        return None;
    }
    let mut body = apply_edits(source, Span::new(0, source.len() as u32), &edits);
    body.push('\n');
    body.push_str(&APPLY.replace("$apply", &prefix));
    Some(body)
}
