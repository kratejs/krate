//! HTML and fine-grained hydration JS codegen from krate-ir.

use krate_diag::escape_html;
use krate_ir::{IrNode, PageIr};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RenderedPage {
    pub html: String,
    pub hydration_js: String,
}

pub fn render_static_nodes(nodes: &[IrNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        write_node(node, &mut out);
    }
    out
}

fn write_node(node: &IrNode, out: &mut String) {
    match node {
        IrNode::Text(text) => out.push_str(&escape_html(text)),
        IrNode::DynamicText { slot_id, .. } => {
            out.push_str(&format!("<!--k:{slot_id}--><!--/k:{slot_id}-->"));
        }
        IrNode::Element {
            tag,
            attrs,
            children,
        } => {
            out.push('<');
            out.push_str(tag);
            for (k, v) in attrs {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                out.push_str(&escape_html(v));
                out.push('"');
            }
            out.push('>');
            for child in children {
                write_node(child, out);
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
    }
}

pub fn render_page(ir: &PageIr) -> RenderedPage {
    RenderedPage {
        html: render_static_nodes(&ir.root),
        hydration_js: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_escaped_element_tree() {
        let ir = PageIr {
            route: "/".to_string(),
            root: vec![IrNode::Element {
                tag: "h1".to_string(),
                attrs: vec![("data-x".to_string(), "a&b".to_string())],
                children: vec![IrNode::Text("Hello <Krate>".to_string())],
            }],
            has_signals: false,
        };
        let rendered = render_page(&ir);
        assert_eq!(
            rendered.html,
            r#"<h1 data-x="a&amp;b">Hello &lt;Krate&gt;</h1>"#
        );
    }
}
