//! Class-name helpers folded at build time, natively: `clsx`, `twMerge`,
//! `cn` and `cva`, with the rules of packages/runtime/src/class-helpers.ts
//! and of the npm packages a shadcn-style project imports them from
//! (clsx, tailwind-merge, class-variance-authority). An argument the build
//! does not know makes the call decline, so the attribute is left to the
//! browser.

use std::rc::Rc;

use krate_eval::{Abort, HostCall, HostFunction, ObjectClass, Value};

use super::class_merge;
use crate::analysis::ClassHelper;

/// A helper bound to an import.
pub(super) struct Helper(pub ClassHelper);

impl<'a> HostFunction<'a> for Helper {
    fn name(&self) -> &str {
        match self.0 {
            ClassHelper::Clsx => "clsx",
            ClassHelper::TwMerge => "twMerge",
            ClassHelper::Cn => "cn",
            ClassHelper::Cva | ClassHelper::NpmCva => "cva",
        }
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        match self.0 {
            ClassHelper::Clsx => Ok(Value::str(tokens(cx, args)?.join(" "))),
            ClassHelper::TwMerge | ClassHelper::Cn => {
                let t = tokens(cx, args)?;
                Ok(Value::str(class_merge::merge(t.iter().map(String::as_str))))
            }
            ClassHelper::Cva | ClassHelper::NpmCva => {
                let spec = Spec::read(cx, args)?;
                Ok(cx.host_function(Rc::new(Variants {
                    spec,
                    npm: self.0 == ClassHelper::NpmCva,
                })))
            }
        }
    }
}

/// The class tokens of clsx arguments: strings and numbers as they are,
/// arrays flattened, objects their keys with truthy values; falsy values
/// are skipped.
fn tokens<'a>(cx: &mut HostCall<'a, '_, '_>, args: &[Value<'a>]) -> Result<Vec<String>, Abort<'a>> {
    let mut out = Vec::new();
    for a in args {
        push_tokens(cx, a, &mut out, 0)?;
    }
    Ok(out)
}

fn push_tokens<'a>(
    cx: &mut HostCall<'a, '_, '_>,
    v: &Value<'a>,
    out: &mut Vec<String>,
    depth: u32,
) -> Result<(), Abort<'a>> {
    if depth > 32 {
        return Err(cx.decline("class value nested too deeply"));
    }
    match v {
        Value::Unknown => Err(cx.decline("dynamic class values")),
        Value::String(s) if !s.is_empty() => {
            out.push(s.to_string());
            Ok(())
        }
        Value::Number(n) if *n != 0.0 && !n.is_nan() => {
            out.push(krate_eval::number_to_string(*n));
            Ok(())
        }
        Value::Object(o) => {
            if let Some(items) = o.array_elements() {
                for item in items.into_iter().flatten() {
                    push_tokens(cx, &item, out, depth + 1)?;
                }
                return Ok(());
            }
            if o.class() != ObjectClass::Object {
                return Err(cx.decline("class value of an unsupported kind"));
            }
            let entries = o
                .own_entries()
                .ok_or_else(|| cx.decline("class object with accessors"))?;
            for (key, value) in entries {
                if value.is_unknown() {
                    return Err(cx.decline("dynamic class values"));
                }
                if crate::lower::jsx::is_truthy(&value) {
                    out.push(key);
                }
            }
            Ok(())
        }
        // Functions, symbols and bigints are not class values the
        // helpers agree on.
        Value::Native(_) | Value::Intrinsic(_) | Value::BigInt(_) => {
            Err(cx.decline("class value of an unsupported kind"))
        }
        _ => Ok(()),
    }
}

/// A `cva(base, config)` declaration, read from its evaluated arguments.
struct Spec<'a> {
    base: Value<'a>,
    /// Variant names in config order, each with its options.
    variants: Option<Vec<(String, Vec<(String, Value<'a>)>)>>,
    defaults: Vec<(String, Value<'a>)>,
    /// The compound rules, as written.
    compound: Vec<Vec<(String, Value<'a>)>>,
}

fn entries<'a>(
    cx: &HostCall<'a, '_, '_>,
    v: &Value<'a>,
) -> Result<Option<Vec<(String, Value<'a>)>>, Abort<'a>> {
    match v {
        Value::Undefined | Value::Null => Ok(None),
        Value::Object(o) if o.class() == ObjectClass::Object => {
            let e = o
                .own_entries()
                .ok_or_else(|| cx.decline("cva configuration with accessors"))?;
            if e.iter().any(|(_, v)| v.is_unknown()) {
                return Err(cx.decline("dynamic variant configuration"));
            }
            Ok(Some(e))
        }
        _ => Err(cx.decline("dynamic variant configuration")),
    }
}

impl<'a> Spec<'a> {
    fn read(cx: &mut HostCall<'a, '_, '_>, args: &[Value<'a>]) -> Result<Self, Abort<'a>> {
        let base = args.first().cloned().unwrap_or(Value::Undefined);
        if base.is_unknown() {
            return Err(cx.decline("dynamic variant configuration"));
        }
        let config = entries(cx, args.get(1).unwrap_or(&Value::Undefined))?;
        let field = |name: &str| {
            config
                .as_ref()
                .and_then(|c| c.iter().find(|(k, _)| k == name))
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::Undefined)
        };
        let variants = match entries(cx, &field("variants"))? {
            None => None,
            Some(list) => {
                let mut out = Vec::new();
                for (name, options) in list {
                    out.push((name, entries(cx, &options)?.unwrap_or_default()));
                }
                Some(out)
            }
        };
        let defaults = entries(cx, &field("defaultVariants"))?.unwrap_or_default();
        let mut compound = Vec::new();
        match field("compoundVariants") {
            Value::Undefined | Value::Null => {}
            Value::Object(o) => {
                let items = o
                    .array_elements()
                    .ok_or_else(|| cx.decline("dynamic variant configuration"))?;
                for item in items {
                    let item = item.unwrap_or(Value::Undefined);
                    let Some(rule) = entries(cx, &item)? else {
                        return Err(cx.decline("dynamic variant configuration"));
                    };
                    compound.push(rule);
                }
            }
            _ => return Err(cx.decline("dynamic variant configuration")),
        }
        Ok(Spec {
            base,
            variants,
            defaults,
            compound,
        })
    }
}

/// The function `cva(..)` returns. `npm` selects class-variance-authority's
/// rules (clsx join, no merging) over the Krate runtime's (twMerge).
struct Variants<'a> {
    spec: Spec<'a>,
    npm: bool,
}

fn get<'v, 'a>(list: &'v [(String, Value<'a>)], key: &str) -> Option<&'v Value<'a>> {
    list.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// The string a variant value selects (`String(v)`); booleans and numbers
/// name their option as their text.
fn key_text(v: &Value<'_>) -> Option<String> {
    match v {
        Value::String(s) => Some(s.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(krate_eval::number_to_string(*n)),
        _ => None,
    }
}

impl<'a> HostFunction<'a> for Variants<'a> {
    fn name(&self) -> &str {
        "variants"
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let props = match args.first() {
            None | Some(Value::Undefined | Value::Null) => Vec::new(),
            Some(v) => entries(cx, v)?.unwrap_or_default(),
        };
        let s = &self.spec;
        let mut parts: Vec<Value<'a>> = vec![s.base.clone()];
        let class = get(&props, "class").cloned().unwrap_or(Value::Undefined);
        let class_name = get(&props, "className").cloned().unwrap_or(Value::Undefined);
        if self.npm {
            let Some(variants) = &s.variants else {
                parts.extend([class, class_name]);
                return Ok(Value::str(tokens(cx, &parts)?.join(" ")));
            };
            // class-variance-authority: a null prop selects nothing, a
            // falsy one falls back to the default (false and 0 count as
            // their text); compound rules compare against the defaults
            // overridden by the props that are not undefined.
            for (name, options) in variants {
                let prop = get(&props, name).cloned().unwrap_or(Value::Undefined);
                if matches!(prop, Value::Null) {
                    continue;
                }
                let key = match npm_key(cx, &prop)? {
                    Some(k) => Some(k),
                    None => npm_key(cx, get(&s.defaults, name).unwrap_or(&Value::Undefined))?,
                };
                let class = key
                    .and_then(|k| get(options, &k).cloned())
                    .unwrap_or(Value::Undefined);
                parts.push(class);
            }
            let selected = |key: &str| -> Value<'a> {
                match get(&props, key) {
                    Some(v) if !matches!(v, Value::Undefined) => v.clone(),
                    _ => get(&s.defaults, key).cloned().unwrap_or(Value::Undefined),
                }
            };
            for rule in &s.compound {
                let matched = rule.iter().all(|(key, want)| {
                    if key == "class" || key == "className" {
                        return true;
                    }
                    let got = selected(key);
                    match want.as_object().and_then(|o| o.array_elements()) {
                        Some(items) => items.iter().any(|i| {
                            i.as_ref()
                                .unwrap_or(&Value::Undefined)
                                .same_value_zero(&got)
                        }),
                        None => want.strict_equals(&got),
                    }
                });
                if matched {
                    for key in ["class", "className"] {
                        parts.extend(get(rule, key).cloned());
                    }
                }
            }
            parts.extend([class, class_name]);
            return Ok(Value::str(tokens(cx, &parts)?.join(" ")));
        }
        // The Krate runtime: a nullish prop falls back to the default,
        // selections are strings, and the result is merged.
        let variants: &[(String, Vec<(String, Value<'a>)>)] = s.variants.as_deref().unwrap_or(&[]);
        let mut selection: Vec<(String, String)> = Vec::new();
        for (name, _) in variants {
            let chosen = match get(&props, name) {
                Some(v) if !v.is_nullish() => Some(v),
                _ => get(&s.defaults, name).filter(|v| !v.is_nullish()),
            };
            if let Some(v) = chosen {
                let text = key_text(v).ok_or_else(|| cx.decline("dynamic variant selection"))?;
                selection.push((name.clone(), text));
            }
        }
        for (name, options) in variants {
            if let Some((_, v)) = selection.iter().find(|(k, _)| k == name)
                && !v.is_empty()
                && let Some(cls) = get(options, v)
                && crate::lower::jsx::is_truthy(cls)
            {
                parts.push(cls.clone());
            }
        }
        for rule in &s.compound {
            // Only `class` is the rule's class here; every other key is a
            // condition.
            let matched = rule.iter().all(|(key, want)| {
                if key == "class" {
                    return true;
                }
                let got: Value<'a> = match selection.iter().find(|(k, _)| k == key) {
                    Some((_, v)) => Value::str(v.clone()),
                    None => get(&s.defaults, key)
                        .filter(|v| !v.is_nullish())
                        .cloned()
                        .unwrap_or(Value::Undefined),
                };
                match want.as_object().and_then(|o| o.array_elements()) {
                    Some(items) => items
                        .iter()
                        .any(|i| i.as_ref().unwrap_or(&Value::Undefined).same_value_zero(&got)),
                    None => want.strict_equals(&got),
                }
            });
            if matched
                && let Some(cls @ Value::String(_)) = get(rule, "class")
            {
                parts.push(cls.clone());
            }
        }
        self.finish(cx, parts, &class, &class_name)
    }
}

/// class-variance-authority's `falsyToString(v)`: the option key it names
/// when that is truthy.
fn npm_key<'a>(cx: &HostCall<'a, '_, '_>, v: &Value<'a>) -> Result<Option<String>, Abort<'a>> {
    Ok(match v {
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) if *n == 0.0 => Some("0".into()),
        v if crate::lower::jsx::is_truthy(v) => {
            Some(key_text(v).ok_or_else(|| cx.decline("dynamic variant selection"))?)
        }
        _ => None,
    })
}

impl<'a> Variants<'a> {
    /// The runtime's tail: `class` (else `className`) when a string, then
    /// twMerge(clsx(parts)).
    fn finish(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        mut parts: Vec<Value<'a>>,
        class: &Value<'a>,
        class_name: &Value<'a>,
    ) -> Result<Value<'a>, Abort<'a>> {
        let extra = if class.is_nullish() { class_name } else { class };
        if extra.is_unknown() {
            return Err(cx.decline("dynamic class values"));
        }
        if matches!(extra, Value::String(_)) {
            parts.push(extra.clone());
        }
        let t = tokens(cx, &parts)?;
        Ok(Value::str(class_merge::merge(t.iter().map(String::as_str))))
    }
}
