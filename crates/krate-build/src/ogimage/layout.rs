//! The element tree of the image renderer and its flexbox layout.

use std::collections::HashMap;

use super::Issues;
use super::SpecNode;
use super::style::{self, Length, Style};
use super::text::{FontSet, TextRun};

pub(crate) struct Node {
    /// Empty for a text run.
    pub tag: String,
    pub text: String,
    pub src: String,
    pub st: Style,
    pub children: Vec<Node>,
    pub img: Option<image::RgbaImage>,
    pub path: String,
    /// The border box, relative to the parent's border box.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub run: Option<TextRun>,
}

/// The tags the renderer accepts; every one is a flex box.
const ELEMENT_TAGS: &[&str] = &[
    "div", "span", "p", "h1", "h2", "h3", "h4", "h5", "h6", "b", "strong", "i", "em", "section",
    "article", "header", "footer", "main", "nav", "ul", "ol", "li", "a", "label", "small", "img",
];

fn heading_size(tag: &str) -> Option<f64> {
    Some(match tag {
        "h1" => 32.0,
        "h2" => 24.0,
        "h3" => 19.0,
        "h4" => 16.0,
        "h5" => 13.0,
        "h6" => 11.0,
        _ => return None,
    })
}

impl Node {
    fn new(tag: &str, st: Style, path: String) -> Node {
        Node {
            tag: tag.to_owned(),
            text: String::new(),
            src: String::new(),
            st,
            children: Vec::new(),
            img: None,
            path,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            run: None,
        }
    }

    fn text_run(text: String, st: Style, path: String) -> Node {
        Node {
            text,
            ..Node::new("", st, path)
        }
    }

    pub fn is_text(&self) -> bool {
        self.tag.is_empty()
    }

    fn horizontal(&self) -> bool {
        !self.st.flex_direction.starts_with("column")
    }

    fn sides(p: &[Length; 4], base: f64) -> [f64; 4] {
        p.map(|l| l.resolve(base).unwrap_or(0.0))
    }

    /// Padding plus border: top, right, bottom, left.
    fn inset(&self, base: f64) -> [f64; 4] {
        let p = Node::sides(&self.st.padding, base);
        [
            p[0] + self.st.border[0],
            p[1] + self.st.border[1],
            p[2] + self.st.border[2],
            p[3] + self.st.border[3],
        ]
    }

    fn margins(&self, base: f64) -> [f64; 4] {
        Node::sides(&self.st.margin, base)
    }
}

/// Builds the renderer's tree from the spec: unknown elements are issues,
/// `display: none` drops a node, and adjacent text children join.
pub(crate) fn build(n: &SpecNode, inherited: &Style, path: &str, is: &mut Issues) -> Option<Node> {
    if n.kind == "text" {
        return Some(Node::text_run(
            n.text.clone(),
            inherited.inherit(),
            path.to_owned(),
        ));
    }
    if n.tag == "svg" {
        let mut layout = n.style.clone().unwrap_or_default();
        layout.retain(|key, _| !super::svg::presentation(key));
        let st = style::compute(Some(&layout), inherited, is, path);
        if st.display == "none" {
            return None;
        }
        let mut node = Node::new("img", st, path.to_owned());
        match super::svg::rasterize(n) {
            Ok(img) => node.img = Some(img),
            Err(message) => {
                is.add(format!("{path}: {message}"));
                return None;
            }
        }
        return Some(node);
    }
    if !ELEMENT_TAGS.contains(&n.tag.as_str()) {
        is.add(format!(
            "{path}: <{}> is not supported (supported elements: div, span, p, h1-h6, b, strong, i, em, img and a few semantic aliases)",
            n.tag
        ));
        return None;
    }
    let mut base = inherited.clone();
    match n.tag.as_str() {
        "b" | "strong" => base.font_weight = 700,
        "i" | "em" => base.font_style = "italic",
        "small" => base.font_size = inherited.font_size * 0.8,
        t => {
            if let Some(size) = heading_size(t) {
                base.font_weight = 700;
                base.font_size = size;
            }
        }
    }
    let st = style::compute(n.style.as_ref(), &base, is, path);
    if st.display == "none" {
        return None;
    }
    let mut nd = Node::new(&n.tag, st, path.to_owned());
    nd.src = n.src.clone();
    if n.tag == "img" {
        return Some(nd);
    }
    let mut pending = String::new();
    let flush = |nd: &mut Node, pending: &mut String| {
        if !pending.is_empty() {
            let st = nd.st.inherit();
            nd.children.push(Node::text_run(
                std::mem::take(pending),
                st,
                format!("{path}>#text"),
            ));
        }
    };
    for (i, c) in n.children.iter().enumerate() {
        if c.kind == "text" {
            pending.push_str(&c.text);
            continue;
        }
        flush(&mut nd, &mut pending);
        let child_path = format!("{path}>{}[{i}]", c.tag);
        if let Some(child) = build(c, &nd.st, &child_path, is) {
            nd.children.push(child);
        }
    }
    flush(&mut nd, &mut pending);
    Some(nd)
}

fn clamp_size(v: f64, lo: Length, hi: Length, base: f64) -> f64 {
    let v = lo.resolve(base).map_or(v, |m| v.max(m));
    hi.resolve(base).map_or(v, |m| v.min(m))
}

pub(crate) struct Layouter<'a> {
    pub fonts: &'a FontSet,
    pub is: &'a mut Issues,
    /// Measured sizes by node address and available width.
    memo: HashMap<(usize, u64), (f64, f64)>,
}

struct FlexItem {
    index: usize,
    margin: [f64; 4],
    base: f64,
    main: f64,
    cross: f64,
    min_main: f64,
    max_main: f64,
    cross_definite: bool,
    grow: f64,
    shrink: f64,
}

impl FlexItem {
    fn margin_main(&self, horizontal: bool) -> f64 {
        if horizontal {
            self.margin[3] + self.margin[1]
        } else {
            self.margin[0] + self.margin[2]
        }
    }

    fn margin_cross(&self, horizontal: bool) -> f64 {
        if horizontal {
            self.margin[0] + self.margin[2]
        } else {
            self.margin[3] + self.margin[1]
        }
    }

    fn main_start(&self, horizontal: bool) -> f64 {
        if horizontal {
            self.margin[3]
        } else {
            self.margin[0]
        }
    }

    fn cross_start(&self, horizontal: bool) -> f64 {
        if horizontal {
            self.margin[0]
        } else {
            self.margin[3]
        }
    }
}

impl<'a> Layouter<'a> {
    pub fn new(fonts: &'a FontSet, is: &'a mut Issues) -> Layouter<'a> {
        Layouter {
            fonts,
            is,
            memo: HashMap::new(),
        }
    }

    /// The border-box size of `n` when its width is limited to `avail_w`
    /// (negative: unconstrained). Explicit sizes win.
    fn measure(&mut self, n: &Node, avail_w: f64) -> (f64, f64) {
        let key = (n as *const Node as usize, avail_w.to_bits());
        if let Some(v) = self.memo.get(&key) {
            return *v;
        }
        let v = self.measure_uncached(n, avail_w);
        self.memo.insert(key, v);
        v
    }

    fn measure_uncached(&mut self, n: &Node, avail_w: f64) -> (f64, f64) {
        if n.is_text() {
            let run = self
                .fonts
                .layout_text(&n.text, &n.st, avail_w, &n.path, self.is);
            return (run.w, run.h);
        }
        let st = &n.st;
        if n.tag == "img" {
            let mut w = st.width.resolve(avail_w).unwrap_or(0.0);
            let mut h = st.height.resolve(-1.0).unwrap_or(0.0);
            if let Some(img) = &n.img {
                let (iw, ih) = (img.width() as f64, img.height() as f64);
                match (st.width.auto(), st.height.auto()) {
                    (true, true) => (w, h) = (iw, ih),
                    (true, false) => w = h * iw / ih,
                    (false, true) => h = w * ih / iw,
                    _ => {}
                }
            }
            return (
                clamp_size(w, st.min_w, st.max_w, avail_w),
                clamp_size(h, st.min_h, st.max_h, -1.0),
            );
        }
        let [it, ir, ib, il] = n.inset(avail_w);
        let fixed_w = st.width.resolve(avail_w);
        let inner_avail = match fixed_w {
            Some(w) => w - il - ir,
            None if avail_w >= 0.0 => {
                let m = n.margins(avail_w);
                avail_w - il - ir - m[1] - m[3]
            }
            None => -1.0,
        };
        let horizontal = n.horizontal();
        let flow: Vec<&Node> = n
            .children
            .iter()
            .filter(|c| c.st.position != "absolute")
            .collect();
        let gap = if horizontal { st.col_gap } else { st.row_gap };
        let (mut cw, mut ch) = (0.0f64, 0.0f64);
        if st.flex_wrap != "nowrap" && horizontal && inner_avail >= 0.0 {
            // A wrapped row: lines of items, each as wide as fits.
            let (mut line_w, mut line_h, mut first) = (0.0f64, 0.0f64, true);
            for c in &flow {
                let (w, h) = self.outer_size(c, inner_avail);
                if !first && line_w + gap + w > inner_avail + 0.01 {
                    cw = cw.max(line_w);
                    ch += line_h + st.row_gap;
                    (line_w, line_h, first) = (0.0, 0.0, true);
                }
                if !first {
                    line_w += gap;
                }
                line_w += w;
                line_h = line_h.max(h);
                first = false;
            }
            cw = cw.max(line_w);
            ch += line_h;
        } else if horizontal {
            // A row: items take their natural width, shrink together when
            // they do not fit, and their text wraps at the width they get.
            let mut widths = Vec::with_capacity(flow.len());
            let mut sum = 0.0;
            let mut shrink_total = 0.0;
            for c in &flow {
                let (w, _) = self.outer_size(c, -1.0);
                widths.push(w);
                sum += w;
                shrink_total += c.st.shrink * w;
            }
            sum += gap * flow.len().saturating_sub(1) as f64;
            if inner_avail >= 0.0 && sum > inner_avail && shrink_total > 0.0 {
                for (w, c) in widths.iter_mut().zip(&flow) {
                    *w = (*w + (inner_avail - sum) * c.st.shrink * *w / shrink_total).max(0.0);
                }
                sum = inner_avail;
            }
            for (c, w) in flow.iter().zip(&widths) {
                let (_, h) = self.outer_size(c, *w);
                ch = ch.max(h);
            }
            cw = sum;
        } else {
            for (i, c) in flow.iter().enumerate() {
                let (w, h) = self.outer_size(c, inner_avail);
                if i > 0 {
                    ch += gap;
                }
                ch += h;
                cw = cw.max(w);
            }
        }
        let w = fixed_w.unwrap_or(cw + il + ir);
        let h = st.height.resolve(-1.0).unwrap_or(ch + it + ib);
        (
            clamp_size(w, st.min_w, st.max_w, avail_w),
            clamp_size(h, st.min_h, st.max_h, -1.0),
        )
    }

    /// The margin-box size of a child.
    fn outer_size(&mut self, c: &Node, avail_w: f64) -> (f64, f64) {
        let (w, h) = self.measure(c, avail_w);
        let m = c.margins(avail_w);
        (w + m[3] + m[1], h + m[0] + m[2])
    }

    /// Places the children of `n`, whose border box is already set.
    pub fn layout_node(&mut self, n: &mut Node) {
        if n.is_text() {
            n.run = Some(
                self.fonts
                    .layout_text(&n.text, &n.st, n.w + 0.01, &n.path, self.is),
            );
            return;
        }
        if n.tag == "img" {
            return;
        }
        let [it, ir, ib, il] = n.inset(n.w);
        let inner_w = n.w - il - ir;
        let inner_h = n.h - it - ib;
        let horizontal = n.horizontal();
        let reverse = n.st.flex_direction.ends_with("reverse");
        let (main_avail, cross_avail, main_gap, cross_gap) = if horizontal {
            (inner_w, inner_h, n.st.col_gap, n.st.row_gap)
        } else {
            (inner_h, inner_w, n.st.row_gap, n.st.col_gap)
        };

        let mut items = Vec::new();
        for (index, c) in n.children.iter().enumerate() {
            if c.st.position == "absolute" {
                continue;
            }
            let (main_def, min_l, max_l) = if horizontal {
                (c.st.width, c.st.min_w, c.st.max_w)
            } else {
                (c.st.height, c.st.min_h, c.st.max_h)
            };
            let basis = if c.st.basis.auto() {
                main_def
            } else {
                c.st.basis
            };
            let base = match basis.resolve(main_avail) {
                Some(v) => v,
                // The natural size: unconstrained for rows.
                None if horizontal => self.measure(c, -1.0).0,
                None => self.measure(c, inner_w).1,
            };
            let min_main = min_l.resolve(main_avail).unwrap_or(0.0);
            let max_main = max_l.resolve(main_avail).unwrap_or(f64::INFINITY);
            items.push(FlexItem {
                index,
                margin: c.margins(inner_w),
                base: base.max(min_main).min(max_main),
                main: 0.0,
                cross: 0.0,
                min_main,
                max_main,
                cross_definite: false,
                grow: c.st.grow,
                shrink: c.st.shrink,
            });
        }

        // Lines.
        let mut lines: Vec<Vec<FlexItem>> = Vec::new();
        if n.st.flex_wrap != "nowrap" {
            let mut cur: Vec<FlexItem> = Vec::new();
            let mut sum = 0.0;
            for item in items {
                let outer = item.base + item.margin_main(horizontal);
                if !cur.is_empty() && sum + main_gap + outer > main_avail + 0.01 {
                    lines.push(std::mem::take(&mut cur));
                    sum = 0.0;
                }
                if !cur.is_empty() {
                    sum += main_gap;
                }
                sum += outer;
                cur.push(item);
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
        } else if !items.is_empty() {
            lines.push(items);
        }

        let mut line_cross = Vec::with_capacity(lines.len());
        for line in &mut lines {
            // Flexible lengths.
            let used: f64 = line
                .iter()
                .map(|i| i.base + i.margin_main(horizontal))
                .sum::<f64>()
                + main_gap * line.len().saturating_sub(1) as f64;
            let free = main_avail - used;
            for i in line.iter_mut() {
                i.main = i.base;
            }
            if free > 0.0 {
                let total: f64 = line.iter().map(|i| i.grow).sum();
                if total > 0.0 {
                    for i in line.iter_mut() {
                        i.main = (i.base + free * i.grow / total).min(i.max_main);
                    }
                }
            } else if free < 0.0 {
                let total: f64 = line.iter().map(|i| i.shrink * i.base).sum();
                if total > 0.0 {
                    for i in line.iter_mut() {
                        i.main = (i.base + free * (i.shrink * i.base) / total).max(i.min_main);
                    }
                }
            }
            // Cross sizes.
            let mut cross = 0.0f64;
            for item in line.iter_mut() {
                let c = &n.children[item.index];
                let cross_def = if horizontal { c.st.height } else { c.st.width };
                if let Some(v) = cross_def.resolve(cross_avail) {
                    item.cross = v;
                    item.cross_definite = true;
                } else {
                    let w = if horizontal {
                        item.main
                    } else {
                        inner_w - item.margin[3] - item.margin[1]
                    };
                    let (mw, mh) = self.measure(c, w + item.margin[3] + item.margin[1]);
                    item.cross = if horizontal { mh } else { mw };
                }
                cross = cross.max(item.cross + item.margin_cross(horizontal));
            }
            line_cross.push(cross);
        }
        // A single line fills the container's cross size; several share
        // what is left.
        if line_cross.len() == 1 {
            line_cross[0] = cross_avail;
        } else if line_cross.len() > 1 {
            let total: f64 =
                line_cross.iter().sum::<f64>() + cross_gap * (line_cross.len() - 1) as f64;
            let extra = cross_avail - total;
            if extra > 0.0 {
                let share = extra / line_cross.len() as f64;
                for c in &mut line_cross {
                    *c += share;
                }
            }
        }

        let mut cross_pos = 0.0;
        for (line, &lb_cross) in lines.iter().zip(&line_cross) {
            let used: f64 = line
                .iter()
                .map(|i| i.main + i.margin_main(horizontal))
                .sum::<f64>()
                + main_gap * line.len().saturating_sub(1) as f64;
            let free = (main_avail - used).max(0.0);
            let count = line.len() as f64;
            let (mut pos, between) = match n.st.justify {
                "flex-end" => (free, main_gap),
                "center" => (free / 2.0, main_gap),
                "space-between" if line.len() > 1 => (0.0, main_gap + free / (count - 1.0)),
                "space-around" => (free / count / 2.0, main_gap + free / count),
                "space-evenly" => (free / (count + 1.0), main_gap + free / (count + 1.0)),
                _ => (0.0, main_gap),
            };
            for item in line {
                let align_items = n.st.align_items;
                let c = &mut n.children[item.index];
                let align = match c.st.align_self {
                    "" | "auto" => align_items,
                    a => a,
                };
                let mut cross_size = item.cross;
                if align == "stretch" && !item.cross_definite {
                    cross_size = lb_cross - item.margin_cross(horizontal);
                    if horizontal && let Some(v) = c.st.max_h.resolve(-1.0) {
                        cross_size = cross_size.min(v);
                    }
                }
                let offset = match align {
                    "flex-end" => lb_cross - cross_size - item.margin_cross(horizontal),
                    "center" => (lb_cross - cross_size - item.margin_cross(horizontal)) / 2.0,
                    _ => 0.0,
                };
                let main_start = pos + item.main_start(horizontal);
                let cross_start = cross_pos + offset + item.cross_start(horizontal);
                if horizontal {
                    (c.x, c.y, c.w, c.h) =
                        (il + main_start, it + cross_start, item.main, cross_size);
                } else {
                    (c.x, c.y, c.w, c.h) =
                        (il + cross_start, it + main_start, cross_size, item.main);
                }
                pos += item.main + item.margin_main(horizontal) + between;
            }
            if reverse {
                // Mirrored along the main axis.
                for item in line {
                    let c = &mut n.children[item.index];
                    if horizontal {
                        c.x = il + (inner_w - (c.x - il) - c.w);
                    } else {
                        c.y = it + (inner_h - (c.y - it) - c.h);
                    }
                }
            }
            cross_pos += lb_cross + cross_gap;
        }
        if n.st.flex_wrap == "wrap-reverse" && lines.len() > 1 {
            for item in lines.iter().flatten() {
                let c = &mut n.children[item.index];
                if horizontal {
                    c.y = it + (inner_h - (c.y - it) - c.h);
                } else {
                    c.x = il + (inner_w - (c.x - il) - c.w);
                }
            }
        }
        for i in 0..n.children.len() {
            if n.children[i].st.position == "absolute" {
                let (x, y, w, h) = self.place_absolute(&n.children[i], il, it, inner_w, inner_h);
                let c = &mut n.children[i];
                (c.x, c.y, c.w, c.h) = (x, y, w, h);
            }
        }
        for c in &mut n.children {
            self.layout_node(c);
        }
    }

    /// The box of an absolutely positioned child against its parent's
    /// padding box, whose content origin is (ox, oy).
    fn place_absolute(
        &mut self,
        c: &Node,
        ox: f64,
        oy: f64,
        inner_w: f64,
        inner_h: f64,
    ) -> (f64, f64, f64, f64) {
        let st = &c.st;
        let left = st.left.resolve(inner_w);
        let right = st.right.resolve(inner_w);
        let top = st.top.resolve(inner_h);
        let bottom = st.bottom.resolve(inner_h);
        let w = match (st.width.resolve(inner_w), left, right) {
            (Some(w), _, _) => w,
            (None, Some(l), Some(r)) => inner_w - l - r,
            _ => self.measure(c, -1.0).0,
        };
        let h = match (st.height.resolve(inner_h), top, bottom) {
            (Some(h), _, _) => h,
            (None, Some(t), Some(b)) => inner_h - t - b,
            _ => self.measure(c, w).1,
        };
        let x = match (left, right) {
            (Some(l), _) => l,
            (None, Some(r)) => inner_w - r - w,
            _ => 0.0,
        };
        let y = match (top, bottom) {
            (Some(t), _) => t,
            (None, Some(b)) => inner_h - b - h,
            _ => 0.0,
        };
        (ox + x, oy + y, w, h)
    }
}
