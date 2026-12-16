//! HTML and fine-grained hydration JS codegen from krate-ir (Stage 5).
//!
//! Until Stage 5 lands this writes the static initial render with
//! hydration markers, using krate-ir's serializer.

use krate_ir::PageIr;
use krate_ir::html::{RenderOptions, render_page as render_ir};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RenderedPage {
    pub html: String,
    pub hydration_js: String,
}

pub fn render_page(ir: &PageIr<'_>) -> RenderedPage {
    RenderedPage {
        html: render_ir(ir, RenderOptions { markers: true }),
        hydration_js: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_ir::{IrContext, Module, compile_page};
    use oxc_allocator::Allocator;

    #[test]
    fn renders_escaped_element_tree() {
        let ctx = IrContext::default();
        let alloc = Allocator::default();
        let src = r#"export default function P() { return <h1 data-x="a&amp;b">{"Hello <Krate>"}</h1>; }"#;
        let module = Module::parse(&alloc, "index.tsx", src, &ctx.tiers).expect("parse");
        let ir = compile_page(&ctx, &alloc, &module, &[]).expect("compile");
        let rendered = render_page(&ir);
        assert_eq!(
            rendered.html,
            r#"<h1 data-x="a&amp;b">Hello &lt;Krate&gt;</h1>"#
        );
    }
}
