//! React element factories preserve the scope and values of existing JSX.

use super::{ApiFn, arg};
use crate::analysis::Api;
use krate_eval::{Abort, HostCall, HostFunction, JsxNode, Value};
use oxc_allocator::{ArenaVec, CloneIn};
use oxc_ast::{ast::*, builder::AstBuilder};
use oxc_span::SPAN;
use std::rc::Rc;

pub(super) struct Children(pub &'static str);

impl<'a> HostFunction<'a> for Children {
    fn name(&self) -> &str {
        self.0
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let children = arg(args, 0);
        if self.0 == "only" {
            return if matches!(&children, Value::Object(o) if o.jsx().is_some()) {
                Ok(children)
            } else {
                Err(cx.decline("Children.only requires one element"))
            };
        }
        if children.is_nullish() {
            if self.0 == "toArray" {
                return cx.array(Vec::new());
            }
            return Ok(if self.0 == "count" {
                Value::Number(0.)
            } else {
                children
            });
        }
        let mut stack = vec![(children, false)];
        let mut count = 0;
        let mut output = Vec::new();
        let mut budget = 100_000;
        while let Some((child, mapped)) = stack.pop() {
            if budget == 0 {
                return Err(cx.decline("child traversal limit"));
            }
            budget -= 1;
            if let Value::Object(o) = &child {
                if let Some(items) = o.array_elements() {
                    if items.len() + stack.len() > budget {
                        return Err(cx.decline("child traversal limit"));
                    }
                    stack.extend(
                        items
                            .into_iter()
                            .rev()
                            .map(|v| (v.unwrap_or(Value::Undefined), mapped)),
                    );
                    continue;
                }
                if o.jsx().is_none() {
                    return Err(cx.decline("unsupported child object"));
                }
            }
            if child.is_unknown() {
                return Ok(Value::Unknown);
            }
            if mapped || self.0 == "toArray" {
                if !child.is_nullish() && !matches!(child, Value::Bool(_)) {
                    output.push(child);
                }
                continue;
            }
            if self.0 != "count" {
                let item = match child {
                    Value::Bool(_) | Value::Undefined => Value::Null,
                    other => other,
                };
                let result = cx.call(
                    &arg(args, 1),
                    arg(args, 2),
                    &[item, Value::Number(count as f64)],
                )?;
                if self.0 == "map" && !result.is_nullish() {
                    if matches!(&result, Value::Object(o) if o.array_elements().is_some()) {
                        stack.push((result, true));
                    } else {
                        output.push(result);
                    }
                }
            }
            count += 1;
        }
        match self.0 {
            "count" => Ok(Value::Number(count as f64)),
            "map" | "toArray" => cx.array(output),
            _ => Ok(Value::Undefined),
        }
    }
}

pub(super) fn element<'a>(
    api: &ApiFn<'a>,
    cx: &mut HostCall<'a, '_, '_>,
    args: &[Value<'a>],
) -> Result<Value<'a>, Abort<'a>> {
    let builder = AstBuilder::new(api.alloc);
    let props = arg(args, 1);
    let (mut el, original) = match (api.api, arg(args, 0)) {
        (Api::CloneElement, Value::Object(o)) if args.len() <= 2 => {
            let Some(j) = o.jsx() else {
                return Ok(Value::Unknown);
            };
            let JsxNode::Element(el) = j.node else {
                return Ok(Value::Unknown);
            };
            (el.clone_in_with_semantic_ids(api.alloc), Some(j))
        }
        (Api::JsxFactory, Value::String(tag)) if crate::dom::is_valid_tag(tag.as_str()) => {
            let name = JSXElementName::new_identifier(
                cx.span(),
                api.alloc.alloc_str(tag.as_str()),
                &builder,
            );
            let opening = JSXOpeningElement::boxed(
                cx.span(),
                name,
                None,
                ArenaVec::new_in(&builder),
                &builder,
            );
            (
                JSXElement::new(
                    cx.span(),
                    opening,
                    ArenaVec::new_in(&builder),
                    None,
                    &builder,
                ),
                None,
            )
        }
        _ => return Ok(Value::Unknown),
    };
    // Empty spans belong only to generated expressions. Keep the original
    // attribute and child values, then spread the replacement props last.
    let mut values = original
        .as_ref()
        .map(|j| (*j.values).clone())
        .unwrap_or_default();
    if values.iter().any(|(span, _)| *span == (0, 0)) {
        return Ok(Value::Unknown);
    }
    if let Value::Object(o) = &props
        && o.enumerable_keys().iter().any(|key| key == "children")
    {
        el.children.clear();
    }
    let spread = JSXAttributeItem::new_spread_attribute(
        SPAN,
        Expression::new_null_literal(SPAN, &builder),
        &builder,
    );
    el.opening_element.attributes.push(spread);
    values.push(((0, 0), Some(props)));
    let node = JsxNode::Element(api.alloc.alloc(el));
    Ok(match original {
        Some(j) => cx.evaluator().jsx_value(node, &j.scope, Rc::new(values)),
        None => cx.jsx(node, values),
    })
}
