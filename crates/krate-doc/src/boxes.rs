//! The per-element report: where each element is and what its styles are.

use crate::fonts::Resolver;
use blitz_dom::{local_name, BaseDocument, Node, NodeId};

/// The computed values reported for every element, in output order.
pub const PROPS: [&str; 19] = [
    "display",
    "position",
    "color",
    "background-color",
    "font-size",
    "font-weight",
    "font-family",
    "line-height",
    "opacity",
    "visibility",
    "overflow-x",
    "overflow-y",
    "border-top-width",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
    "z-index",
    "transform",
];

#[derive(Clone, Debug)]
pub struct ElementBox {
    pub node: NodeId,
    pub tag: String,
    pub id: String,
    pub classes: Vec<String>,
    /// Index of the parent element in the list, or -1 for the root.
    pub parent: i32,
    /// Border box in page coordinates: x, y, width, height. Transforms of the
    /// element and its ancestors are applied, as getBoundingClientRect does.
    pub rect: [f64; 4],
    /// Characters of text directly inside the element, outer whitespace of
    /// each text node not counted.
    pub text: usize,
    /// One value per entry of `PROPS`. `font-family` is the first family of
    /// the list that resolves to a font.
    pub style: Vec<String>,
    /// The computed `font-family` list.
    pub font_family_list: String,
}

pub fn collect(doc: &BaseDocument, fonts: &mut Resolver) -> Vec<ElementBox> {
    let mut out = Vec::new();
    let scroll = doc.viewport_scroll();
    walk(
        doc,
        fonts,
        doc.root_element(),
        -1,
        (scroll.x, scroll.y),
        &mut out,
    );
    out
}

fn walk(
    doc: &BaseDocument,
    fonts: &mut Resolver,
    node: &Node,
    parent: i32,
    scroll: (f64, f64),
    out: &mut Vec<ElementBox>,
) {
    let Some(el) = node.element_data() else {
        return;
    };
    let rect = doc
        .get_transformed_bounding_rect(node.id)
        .map(|r| [r.x + scroll.0, r.y + scroll.1, r.width, r.height])
        .unwrap_or([0.0; 4]);
    let mut font_family_list = String::new();
    let style = PROPS
        .iter()
        .map(|&prop| {
            let value = doc.resolved_style_value(node.id, prop);
            if prop != "font-family" {
                return value;
            }
            font_family_list = value;
            node.primary_styles()
                .map(|s| fonts.first_available(&s.get_font().font_family.families))
                .unwrap_or_default()
        })
        .collect();
    let index = out.len() as i32;
    out.push(ElementBox {
        node: node.id,
        tag: el.name.local.to_string(),
        id: el.attr(local_name!("id")).unwrap_or("").to_string(),
        classes: el
            .attr(local_name!("class"))
            .map(|c| c.split_ascii_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
        parent,
        rect,
        text: node
            .children
            .iter()
            .filter_map(|&id| doc.get_node(id)?.text_data())
            .map(|t| t.content.trim().chars().count())
            .sum(),
        style,
        font_family_list,
    });
    // A template's contents live in a separate fragment, not in `children`.
    for &child in &node.children {
        if let Some(child) = doc.get_node(child) {
            walk(doc, fonts, child, index, scroll, out);
        }
    }
}

/// Writes the list as the `elements` array of the comparison format.
pub fn write_json(boxes: &[ElementBox], out: &mut String) {
    out.push('[');
    for (i, b) in boxes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"tag\":");
        json_str(&b.tag, out);
        out.push_str(",\"id\":");
        json_str(&b.id, out);
        out.push_str(",\"class\":[");
        for (j, c) in b.classes.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            json_str(c, out);
        }
        out.push_str(&format!(
            "],\"parent\":{},\"text\":{},\"rect\":[{},{},{},{}],\"style\":{{",
            b.parent,
            b.text,
            num(b.rect[0]),
            num(b.rect[1]),
            num(b.rect[2]),
            num(b.rect[3])
        ));
        for (j, value) in b.style.iter().enumerate() {
            json_str(PROPS[j], out);
            out.push(':');
            json_str(value, out);
            out.push(',');
        }
        out.push_str("\"font-family-list\":");
        json_str(&b.font_family_list, out);
        out.push_str("}}");
    }
    out.push(']');
}

fn num(v: f64) -> String {
    if v.is_finite() {
        format!("{}", (v * 1000.0).round() / 1000.0)
    } else {
        "0".to_string()
    }
}

pub fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings() {
        let mut s = String::new();
        json_str("a\"b\\c\n\u{1}", &mut s);
        assert_eq!(s, "\"a\\\"b\\\\c\\n\\u0001\"");
        assert_eq!(num(1.23456), "1.235");
        assert_eq!(num(f64::NAN), "0");
    }
}
