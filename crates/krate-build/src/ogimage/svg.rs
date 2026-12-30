//! Translate only vector geometry and local paint references. Never accept
//! arbitrary XML, resource loaders, scripts, filters, fonts or foreign content.
use super::SpecNode;
use resvg::{tiny_skia, usvg};
use std::fmt::Write;

fn name(key: &str) -> &str {
    match key {
        "strokeWidth" => "stroke-width",
        "strokeLinecap" => "stroke-linecap",
        "strokeLinejoin" => "stroke-linejoin",
        "strokeMiterlimit" => "stroke-miterlimit",
        "strokeDasharray" => "stroke-dasharray",
        "strokeDashoffset" => "stroke-dashoffset",
        "strokeOpacity" => "stroke-opacity",
        "fillRule" => "fill-rule",
        "fillOpacity" => "fill-opacity",
        "clipPath" => "clip-path",
        "clipRule" => "clip-rule",
        "stopColor" => "stop-color",
        "stopOpacity" => "stop-opacity",
        _ => key,
    }
}

pub(super) fn presentation(key: &str) -> bool {
    matches!(
        name(key),
        "fill"
            | "stroke"
            | "color"
            | "opacity"
            | "stroke-width"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-miterlimit"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "stroke-opacity"
            | "fill-rule"
            | "fill-opacity"
            | "clip-path"
            | "clip-rule"
            | "stop-color"
            | "stop-opacity"
            | "transform"
    )
}

fn write_node(node: &SpecNode, out: &mut String, depth: usize) -> Result<(), String> {
    let tag = node.tag.as_str();
    if depth > 32 || out.len() > 512 * 1024 {
        return Err("SVG exceeds size or depth limit".into());
    }
    if node.kind == "text" && node.text.trim().is_empty() {
        return Ok(());
    }
    if !matches!(
        tag,
        "svg"
            | "path"
            | "circle"
            | "ellipse"
            | "rect"
            | "line"
            | "polygon"
            | "polyline"
            | "g"
            | "defs"
            | "linearGradient"
            | "radialGradient"
            | "stop"
            | "clipPath"
    ) {
        return Err(format!("unsupported SVG element <{tag}>"));
    }
    write!(out, "<{tag}").unwrap();
    if depth == 0 {
        out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"")
    }
    let mut attrs = std::collections::BTreeMap::new();
    for (key, value) in node.attrs.iter().chain(node.style.iter().flatten()) {
        let k = name(key);
        if !presentation(k)
            && !matches!(
                k,
                "id" | "viewBox"
                    | "preserveAspectRatio"
                    | "d"
                    | "points"
                    | "x"
                    | "y"
                    | "x1"
                    | "x2"
                    | "y1"
                    | "y2"
                    | "width"
                    | "height"
                    | "cx"
                    | "cy"
                    | "r"
                    | "rx"
                    | "ry"
                    | "fx"
                    | "fy"
                    | "offset"
                    | "gradientUnits"
                    | "gradientTransform"
                    | "spreadMethod"
                    | "clipPathUnits"
            )
        {
            continue;
        }
        let v = match value {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => continue,
        };
        if v.len() > 512 * 1024
            || (v.to_ascii_lowercase().contains("url(")
                && !(v.starts_with("url(#") && v.ends_with(')') && v.matches('(').count() == 1))
        {
            return Err(format!("invalid SVG {k} or external reference"));
        }
        attrs.insert(k, v);
    }
    if tag == "path" && attrs.get("d").is_none_or(|v| v.trim().is_empty()) {
        return Err("SVG path needs d".into());
    }
    for (k, v) in attrs {
        write!(out, " {k}=\"{}\"", krate_diag::escape::html_attr(&v)).unwrap();
    }
    out.push('>');
    for child in &node.children {
        write_node(child, out, depth + 1)?;
    }
    write!(out, "</{tag}>").unwrap();
    Ok(())
}

pub(super) fn rasterize(node: &SpecNode) -> Result<image::RgbaImage, String> {
    let mut xml = String::new();
    write_node(node, &mut xml, 0)?;
    if xml.len() > 512 * 1024 {
        return Err("SVG exceeds size limit".into());
    }
    let tree = usvg::Tree::from_str(&xml, &usvg::Options::default())
        .map_err(|e| format!("invalid SVG: {e}"))?;
    if tree.root().children().is_empty() {
        return Err("SVG contains no drawable geometry".into());
    }
    let size = tree.size();
    if size.width() > 4096. || size.height() > 4096. {
        return Err("SVG dimensions exceed 4096 pixels".into());
    }
    let (w, h) = (size.width().ceil() as u32, size.height().ceil() as u32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("invalid SVG size")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    Ok(image::RgbaImage::from_fn(w, h, |x, y| {
        let p = pixmap.pixels()[(y * w + x) as usize].demultiply();
        image::Rgba([p.red(), p.green(), p.blue(), p.alpha()])
    }))
}
