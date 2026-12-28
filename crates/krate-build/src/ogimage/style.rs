//! The style subset of the image renderer: CSS values read from a JSX
//! `style` object over the inherited style.

use serde_json::{Map, Value};

use super::Issues;
use super::color::{Rgba, parse_color, split_args, split_spaces};

/// A CSS length: auto, pixels or a percentage of the parent.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) enum Length {
    #[default]
    Auto,
    Px(f64),
    Percent(f64),
}

impl Length {
    pub fn auto(self) -> bool {
        self == Length::Auto
    }

    /// The pixel value against `base` (the parent's size, negative when
    /// unknown).
    pub fn resolve(self, base: f64) -> Option<f64> {
        match self {
            Length::Px(v) => Some(v),
            Length::Percent(p) if base >= 0.0 => Some(base * p / 100.0),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GradientStop {
    pub c: Rgba,
    /// 0..1 of the gradient line; negative when unplaced.
    pub pos: f64,
    /// A stop placed in pixels; a fraction once the line's length is known.
    pub px: Option<f64>,
}

#[derive(Debug, Clone)]
pub(crate) struct Gradient {
    pub kind: GradientKind,
    pub stops: Vec<GradientStop>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum GradientKind {
    /// Degrees, CSS convention (0 = to top).
    Linear(f64),
    Radial {
        center: [Length; 2],
        size: RadialSize,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum RadialSize {
    Radii(Length, Length),
    Extent {
        circle: bool,
        closest: bool,
        corner: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Shadow {
    pub x: f64,
    pub y: f64,
    pub blur: f64,
    pub spread: f64,
    pub c: Rgba,
}

#[derive(Debug, Clone)]
pub(crate) struct Style {
    pub display: &'static str,
    pub flex_direction: &'static str,
    pub flex_wrap: &'static str,
    pub justify: &'static str,
    pub align_items: &'static str,
    pub align_self: &'static str,
    pub grow: f64,
    pub shrink: f64,
    pub basis: Length,
    pub width: Length,
    pub height: Length,
    pub min_w: Length,
    pub min_h: Length,
    pub max_w: Length,
    pub max_h: Length,
    /// Top, right, bottom, left.
    pub margin: [Length; 4],
    pub padding: [Length; 4],
    pub border: [f64; 4],
    pub border_color: Rgba,
    pub position: &'static str,
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
    pub left: Length,
    pub row_gap: f64,
    pub col_gap: f64,
    pub overflow: &'static str,
    pub bg: Rgba,
    pub bg_images: Vec<Gradient>,
    pub opacity: f64,
    /// Top left, top right, bottom right, bottom left.
    pub radius: [f64; 4],
    pub shadows: Vec<Shadow>,
    pub color: Rgba,
    pub font_family: Vec<String>,
    pub font_size: f64,
    pub font_weight: i64,
    pub font_style: &'static str,
    /// A multiplier when > 0 and `line_height_px` is 0.
    pub line_height: f64,
    pub line_height_px: f64,
    pub letter_spacing: f64,
    pub text_align: &'static str,
    pub text_transform: &'static str,
    pub white_space: &'static str,
    pub text_overflow: &'static str,
    pub object_fit: &'static str,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            display: "flex",
            flex_direction: "row",
            flex_wrap: "nowrap",
            justify: "flex-start",
            align_items: "stretch",
            align_self: "",
            grow: 0.0,
            shrink: 1.0,
            basis: Length::Auto,
            width: Length::Auto,
            height: Length::Auto,
            min_w: Length::Auto,
            min_h: Length::Auto,
            max_w: Length::Auto,
            max_h: Length::Auto,
            margin: [Length::Auto; 4],
            padding: [Length::Auto; 4],
            border: [0.0; 4],
            border_color: Rgba::default(),
            position: "relative",
            top: Length::Auto,
            right: Length::Auto,
            bottom: Length::Auto,
            left: Length::Auto,
            row_gap: 0.0,
            col_gap: 0.0,
            overflow: "visible",
            bg: Rgba::default(),
            bg_images: Vec::new(),
            opacity: 1.0,
            radius: [0.0; 4],
            shadows: Vec::new(),
            color: Rgba::BLACK,
            font_family: vec!["sans-serif".into()],
            font_size: 16.0,
            font_weight: 400,
            font_style: "normal",
            line_height: 0.0,
            line_height_px: 0.0,
            letter_spacing: 0.0,
            text_align: "left",
            text_transform: "none",
            white_space: "normal",
            text_overflow: "",
            object_fit: "fill",
        }
    }
}

impl Style {
    /// The properties that cascade into a child, over the defaults.
    pub fn inherit(&self) -> Style {
        Style {
            color: self.color,
            font_family: self.font_family.clone(),
            font_size: self.font_size,
            font_weight: self.font_weight,
            font_style: self.font_style,
            line_height: self.line_height,
            line_height_px: self.line_height_px,
            letter_spacing: self.letter_spacing,
            text_align: self.text_align,
            text_transform: self.text_transform,
            white_space: self.white_space,
            text_overflow: self.text_overflow,
            ..Style::default()
        }
    }

    pub fn line_height_for(&self, natural: f64) -> f64 {
        if self.line_height_px > 0.0 {
            self.line_height_px
        } else if self.line_height > 0.0 {
            self.line_height * self.font_size
        } else {
            natural
        }
    }
}

/// Accepted properties with no visual effect here.
const IGNORED: &[&str] = &[
    "boxSizing",
    "cursor",
    "pointerEvents",
    "userSelect",
    "wordBreak",
    "textRendering",
    "WebkitFontSmoothing",
    "fontSmooth",
    "fontKerning",
];

/// Reads the style object of an element over the inherited style.
pub(crate) fn compute(
    raw: Option<&Map<String, Value>>,
    inherited: &Style,
    is: &mut Issues,
    at: &str,
) -> Style {
    let mut st = inherited.inherit();
    let Some(raw) = raw else { return st };
    let mut p = Parser {
        st: &mut st,
        is,
        at,
    };
    // The font size first: em units depend on it.
    if let Some(v) = raw.get("fontSize")
        && let Some(f) = p.px_value("fontSize", v, inherited.font_size)
    {
        p.st.font_size = f;
    }
    for (prop, v) in raw {
        if prop == "fontSize" || IGNORED.contains(&prop.as_str()) {
            continue;
        }
        p.apply(prop, v);
    }
    st
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn display_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A number as Go's FormatFloat(n, 'f', -1) writes it.
fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn fields_of(v: &Value) -> Vec<String> {
    match v {
        Value::Number(_) => num(v).map(fmt_num).into_iter().collect(),
        Value::String(s) => s.split_whitespace().map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Expands a 1 to 4 value shorthand to top, right, bottom, left.
fn box_values(vals: &[String]) -> Option<[String; 4]> {
    let v = |i: usize| vals[i].clone();
    Some(match vals.len() {
        1 => [v(0), v(0), v(0), v(0)],
        2 => [v(0), v(1), v(0), v(1)],
        3 => [v(0), v(1), v(2), v(1)],
        4 => [v(0), v(1), v(2), v(3)],
        _ => return None,
    })
}

struct Parser<'a> {
    st: &'a mut Style,
    is: &'a mut Issues,
    at: &'a str,
}

impl Parser<'_> {
    fn bad(&mut self, prop: &str, v: &str) {
        self.is
            .add(format!("{}: {prop}: {v} is not supported", self.at));
    }

    fn bad_value(&mut self, prop: &str, v: &Value) {
        let s = display_value(v);
        self.bad(prop, &s);
    }

    /// Reads 12, "12px", "50%", "auto" (rem is 16px, em the font size).
    fn length(&mut self, prop: &str, v: &Value, font_size: f64) -> Option<Length> {
        if let Some(n) = num(v) {
            return Some(Length::Px(n));
        }
        let Some(s) = v.as_str() else {
            self.bad_value(prop, v);
            return None;
        };
        self.length_str(prop, s, font_size)
    }

    fn length_str(&mut self, prop: &str, s: &str, font_size: f64) -> Option<Length> {
        let s = s.trim();
        let parsed = if s == "auto" || s.is_empty() {
            Some(Length::Auto)
        } else if let Some(n) = s.strip_suffix("px") {
            n.parse().ok().map(Length::Px)
        } else if let Some(n) = s.strip_suffix('%') {
            n.parse().ok().map(Length::Percent)
        } else if let Some(n) = s.strip_suffix("rem") {
            n.parse::<f64>().ok().map(|f| Length::Px(f * 16.0))
        } else if let Some(n) = s.strip_suffix("em") {
            n.parse::<f64>().ok().map(|f| Length::Px(f * font_size))
        } else {
            s.parse().ok().map(Length::Px)
        };
        if parsed.is_none() {
            self.bad(prop, s);
        }
        parsed
    }

    /// A length in pixels; a percentage is not accepted.
    fn px_value(&mut self, prop: &str, v: &Value, font_size: f64) -> Option<f64> {
        match self.length(prop, v, font_size)? {
            Length::Percent(_) => {
                self.bad_value(prop, v);
                None
            }
            Length::Px(n) => Some(n),
            Length::Auto => Some(0.0),
        }
    }

    fn px_str(&mut self, prop: &str, s: &str, font_size: f64) -> Option<f64> {
        match self.length_str(prop, s, font_size)? {
            Length::Percent(_) => {
                self.bad(prop, s);
                None
            }
            Length::Px(n) => Some(n),
            Length::Auto => Some(0.0),
        }
    }

    fn color(&mut self, prop: &str, v: &Value) -> Option<Rgba> {
        let Some(s) = v.as_str() else {
            self.bad_value(prop, v);
            return None;
        };
        if let Some(c) = parse_color(s) {
            return Some(c);
        }
        if s.trim().eq_ignore_ascii_case("currentcolor") {
            return Some(self.st.color);
        }
        self.bad(prop, s);
        None
    }

    fn keyword(&mut self, prop: &str, v: &Value, allowed: &[&'static str]) -> Option<&'static str> {
        let s = v.as_str().unwrap_or("");
        let found = allowed.iter().find(|a| **a == s).copied();
        if found.is_none() {
            self.bad_value(prop, v);
        }
        found
    }

    fn apply(&mut self, prop: &str, v: &Value) {
        let fs = self.st.font_size;
        macro_rules! set_keyword {
            ($field:ident, $($allowed:literal),+) => {
                if let Some(s) = self.keyword(prop, v, &[$($allowed),+]) {
                    self.st.$field = s;
                }
            };
        }
        match prop {
            "display" => set_keyword!(display, "flex", "none"),
            "flexDirection" => {
                set_keyword!(
                    flex_direction,
                    "row",
                    "column",
                    "row-reverse",
                    "column-reverse"
                )
            }
            "flexWrap" => set_keyword!(flex_wrap, "nowrap", "wrap", "wrap-reverse"),
            "justifyContent" => set_keyword!(
                justify,
                "flex-start",
                "flex-end",
                "center",
                "space-between",
                "space-around",
                "space-evenly"
            ),
            "alignItems" => set_keyword!(
                align_items,
                "stretch",
                "flex-start",
                "flex-end",
                "center",
                "baseline"
            ),
            "alignSelf" => set_keyword!(
                align_self,
                "auto",
                "stretch",
                "flex-start",
                "flex-end",
                "center",
                "baseline"
            ),
            "flexGrow" | "flexShrink" => match num(v) {
                Some(f) if prop == "flexGrow" => self.st.grow = f,
                Some(f) => self.st.shrink = f,
                None => self.bad_value(prop, v),
            },
            "flexBasis" => {
                if let Some(l) = self.length(prop, v, fs) {
                    self.st.basis = l;
                }
            }
            "flex" => self.flex_shorthand(v),
            "width" | "height" | "minWidth" | "minHeight" | "maxWidth" | "maxHeight" | "top"
            | "right" | "bottom" | "left" => {
                let l = self.length(prop, v, fs).unwrap_or_default();
                let st = &mut *self.st;
                *match prop {
                    "width" => &mut st.width,
                    "height" => &mut st.height,
                    "minWidth" => &mut st.min_w,
                    "minHeight" => &mut st.min_h,
                    "maxWidth" => &mut st.max_w,
                    "maxHeight" => &mut st.max_h,
                    "top" => &mut st.top,
                    "right" => &mut st.right,
                    "bottom" => &mut st.bottom,
                    _ => &mut st.left,
                } = l;
            }
            "margin" | "padding" => {
                let Some(vals) = box_values(&fields_of(v)) else {
                    self.bad_value(prop, v);
                    return;
                };
                for (i, s) in vals.iter().enumerate() {
                    let l = self.length_str(prop, s, fs).unwrap_or_default();
                    if prop == "margin" {
                        self.st.margin[i] = l;
                    } else {
                        self.st.padding[i] = l;
                    }
                }
            }
            "marginTop" | "marginRight" | "marginBottom" | "marginLeft" | "paddingTop"
            | "paddingRight" | "paddingBottom" | "paddingLeft" => {
                let side = prop
                    .trim_start_matches("margin")
                    .trim_start_matches("padding");
                let i = ["Top", "Right", "Bottom", "Left"]
                    .iter()
                    .position(|s| *s == side)
                    .unwrap_or(0);
                let l = self.length(prop, v, fs).unwrap_or_default();
                if prop.starts_with("margin") {
                    self.st.margin[i] = l;
                } else {
                    self.st.padding[i] = l;
                }
            }
            "position" => set_keyword!(position, "relative", "absolute"),
            "gap" => {
                let vals = fields_of(v);
                if vals.is_empty() || vals.len() > 2 {
                    self.bad_value(prop, v);
                    return;
                }
                let r = self.px_str(prop, &vals[0], fs).unwrap_or(0.0);
                let c = match vals.get(1) {
                    Some(c) => self.px_str(prop, c, fs).unwrap_or(0.0),
                    None => r,
                };
                self.st.row_gap = r;
                self.st.col_gap = c;
            }
            "rowGap" => self.st.row_gap = self.px_value(prop, v, fs).unwrap_or(0.0),
            "columnGap" => self.st.col_gap = self.px_value(prop, v, fs).unwrap_or(0.0),
            "overflow" => set_keyword!(overflow, "visible", "hidden"),
            "backgroundColor" => {
                if let Some(c) = self.color(prop, v) {
                    self.st.bg = c;
                }
            }
            "background" | "backgroundImage" => match v.as_str() {
                Some(s) => self.background_image(prop, s),
                None => self.bad_value(prop, v),
            },
            "opacity" => match num(v) {
                Some(f) => self.st.opacity = f.clamp(0.0, 1.0),
                None => self.bad_value(prop, v),
            },
            "borderRadius" | "borderWidth" => {
                let Some(vals) = box_values(&fields_of(v)) else {
                    self.bad_value(prop, v);
                    return;
                };
                for (i, s) in vals.iter().enumerate() {
                    let n = self.px_str(prop, s, fs).unwrap_or(0.0);
                    if prop == "borderRadius" {
                        self.st.radius[i] = n;
                    } else {
                        self.st.border[i] = n;
                    }
                }
            }
            "borderTopLeftRadius"
            | "borderTopRightRadius"
            | "borderBottomRightRadius"
            | "borderBottomLeftRadius" => {
                let i = match prop {
                    "borderTopLeftRadius" => 0,
                    "borderTopRightRadius" => 1,
                    "borderBottomRightRadius" => 2,
                    _ => 3,
                };
                self.st.radius[i] = self.px_value(prop, v, fs).unwrap_or(0.0);
            }
            "border" => self.border_shorthand(v, [true; 4]),
            "borderTop" => self.border_shorthand(v, [true, false, false, false]),
            "borderRight" => self.border_shorthand(v, [false, true, false, false]),
            "borderBottom" => self.border_shorthand(v, [false, false, true, false]),
            "borderLeft" => self.border_shorthand(v, [false, false, false, true]),
            "borderColor" => {
                if let Some(c) = self.color(prop, v) {
                    self.st.border_color = c;
                }
            }
            "borderStyle" => {
                self.keyword(prop, v, &["solid"]);
            }
            "boxShadow" => self.box_shadow(v),
            "color" => {
                if let Some(c) = self.color(prop, v) {
                    self.st.color = c;
                }
            }
            "fontFamily" => match v.as_str() {
                Some(s) => {
                    self.st.font_family = s
                        .split(',')
                        .map(|f| f.trim().trim_matches(['"', '\'']).to_owned())
                        .collect();
                }
                None => self.bad_value(prop, v),
            },
            "fontWeight" => {
                if let Some(f) = num(v) {
                    self.st.font_weight = f as i64;
                    return;
                }
                match v.as_str() {
                    Some("normal") => self.st.font_weight = 400,
                    Some("bold") => self.st.font_weight = 700,
                    Some(s) => match s.parse::<i64>() {
                        Ok(n) => self.st.font_weight = n,
                        Err(_) => self.bad_value(prop, v),
                    },
                    None => self.bad_value(prop, v),
                }
            }
            "fontStyle" => set_keyword!(font_style, "normal", "italic"),
            "lineHeight" => {
                if let Some(f) = num(v) {
                    self.st.line_height = f;
                    self.st.line_height_px = 0.0;
                } else if v.as_str() == Some("normal") {
                    self.st.line_height = 0.0;
                    self.st.line_height_px = 0.0;
                } else if let Some(Length::Px(n)) = self.length(prop, v, fs) {
                    self.st.line_height = 0.0;
                    self.st.line_height_px = n;
                }
            }
            "letterSpacing" => self.st.letter_spacing = self.px_value(prop, v, fs).unwrap_or(0.0),
            "textAlign" => {
                if let Some(s) = self.keyword(prop, v, &["left", "center", "right", "start", "end"])
                {
                    self.st.text_align = match s {
                        "start" => "left",
                        "end" => "right",
                        s => s,
                    };
                }
            }
            "textTransform" => {
                set_keyword!(
                    text_transform,
                    "none",
                    "uppercase",
                    "lowercase",
                    "capitalize"
                )
            }
            "whiteSpace" => set_keyword!(white_space, "normal", "nowrap", "pre", "pre-wrap"),
            "textOverflow" => set_keyword!(text_overflow, "clip", "ellipsis"),
            "objectFit" => set_keyword!(object_fit, "fill", "contain", "cover"),
            _ => self.is.add(format!(
                "{}: the style property {prop:?} is not supported",
                self.at
            )),
        }
    }

    fn flex_shorthand(&mut self, v: &Value) {
        if let Some(f) = num(v) {
            self.st.grow = f;
            self.st.shrink = 1.0;
            self.st.basis = Length::Px(0.0);
            return;
        }
        let Some(s) = v.as_str() else {
            self.bad_value("flex", v);
            return;
        };
        match s.trim() {
            "none" => {
                (self.st.grow, self.st.shrink, self.st.basis) = (0.0, 0.0, Length::Auto);
                return;
            }
            "auto" => {
                (self.st.grow, self.st.shrink, self.st.basis) = (1.0, 1.0, Length::Auto);
                return;
            }
            _ => {}
        }
        (self.st.grow, self.st.shrink, self.st.basis) = (1.0, 1.0, Length::Px(0.0));
        let fs = self.st.font_size;
        for (i, part) in s.split_whitespace().enumerate() {
            if i < 2
                && let Ok(f) = part.parse::<f64>()
            {
                if i == 0 {
                    self.st.grow = f;
                } else {
                    self.st.shrink = f;
                }
                continue;
            }
            if let Some(l) = self.length_str("flex", part, fs) {
                self.st.basis = l;
            }
        }
    }

    fn border_shorthand(&mut self, v: &Value, sides: [bool; 4]) {
        let s = match (num(v), v.as_str()) {
            (Some(n), _) => format!("{}px solid black", fmt_num(n)),
            (None, Some(s)) => s.to_owned(),
            _ => {
                self.bad_value("border", v);
                return;
            }
        };
        let mut width = 1.0;
        let mut col = self.st.color;
        let fs = self.st.font_size;
        for part in split_spaces(&s) {
            match part {
                "solid" => {}
                "none" | "hidden" => width = 0.0,
                "dashed" | "dotted" | "double" => self.bad("border", part),
                _ => {
                    if let Some(c) = parse_color(part) {
                        col = c;
                    } else if let Some(Length::Px(n)) = self.length_str("border", part, fs) {
                        width = n;
                    }
                }
            }
        }
        for (i, on) in sides.iter().enumerate() {
            if *on {
                self.st.border[i] = width;
            }
        }
        self.st.border_color = col;
    }

    fn background_image(&mut self, prop: &str, s: &str) {
        let mut layers = split_args(s);
        // Only the last layer of the shorthand may supply a solid colour.
        if prop == "background"
            && let Some(c) = layers.last().and_then(|v| parse_color(v))
        {
            self.st.bg = c;
            layers.pop();
        }
        for layer in layers {
            match self.gradient(layer) {
                Some(g) => self.st.bg_images.push(g),
                None => self.bad(prop, layer),
            }
        }
    }

    fn gradient(&self, s: &str) -> Option<Gradient> {
        let open = s.find('(')?;
        let inner = s.strip_suffix(')')?.get(open + 1..)?;
        let mut args = split_args(inner);
        let first = *args.first()?;
        let kind = match s[..open].trim() {
            "linear-gradient" if first.ends_with("deg") => {
                args.remove(0);
                GradientKind::Linear(first.strip_suffix("deg")?.parse().ok()?)
            }
            "linear-gradient" if first.starts_with("to ") => {
                args.remove(0);
                GradientKind::Linear(match first {
                    "to top" => 0.0,
                    "to right" => 90.0,
                    "to bottom" => 180.0,
                    "to left" => 270.0,
                    "to top right" | "to right top" => 45.0,
                    "to bottom right" | "to right bottom" => 135.0,
                    "to bottom left" | "to left bottom" => 225.0,
                    "to top left" | "to left top" => 315.0,
                    _ => return None,
                })
            }
            "linear-gradient" => GradientKind::Linear(180.0),
            "radial-gradient" => {
                let geometry = if parse_color(split_spaces(first).first()?).is_some() {
                    ""
                } else {
                    args.remove(0)
                };
                self.radial(geometry)?
            }
            _ => return None,
        };
        let mut g = Gradient {
            kind,
            stops: Vec::new(),
        };
        for a in args {
            let parts = split_spaces(a);
            let c = parse_color(parts.first()?)?;
            // A stop takes zero, one or two positions.
            if parts.len() > 3 {
                return None;
            }
            if parts.len() == 1 {
                g.stops.push(GradientStop {
                    c,
                    pos: -1.0,
                    px: None,
                });
                continue;
            }
            for pos in &parts[1..] {
                g.stops.push(self.stop_position(pos, c)?);
            }
        }
        (g.stops.len() >= 2).then_some(g)
    }

    fn radial(&self, geometry: &str) -> Option<GradientKind> {
        let mut words: Vec<_> = geometry.split_whitespace().collect();
        let mut center = [Length::Percent(50.0); 2];
        if let Some(at) = words.iter().position(|s| *s == "at") {
            let (x, y) = match &words[at + 1..] {
                [y @ ("top" | "bottom")] => ("center", *y),
                [x] => (*x, "center"),
                [y @ ("top" | "bottom"), x] | [y, x @ ("left" | "right")] => (*x, *y),
                [x, y] => (*x, *y),
                _ => return None,
            };
            let axis = |s, start, end| match s {
                "center" => Some(Length::Percent(50.0)),
                _ if s == start => Some(Length::Percent(0.0)),
                _ if s == end => Some(Length::Percent(100.0)),
                _ => self.gradient_length(s),
            };
            center = [axis(x, "left", "right")?, axis(y, "top", "bottom")?];
            words.truncate(at);
        }
        let shape = words
            .iter()
            .position(|s| matches!(*s, "circle" | "ellipse"))
            .map(|i| words.remove(i));
        let radius = |s| {
            self.gradient_length(s)
                .filter(|r| r.resolve(100.0).is_some_and(|n| n >= 0.0))
        };
        let size = match words.as_slice() {
            [] | ["closest-side" | "closest-corner" | "farthest-side" | "farthest-corner"] => {
                let extent = words.first().copied().unwrap_or("farthest-corner");
                RadialSize::Extent {
                    circle: shape == Some("circle"),
                    closest: extent.starts_with("closest"),
                    corner: extent.ends_with("corner"),
                }
            }
            [x, y] if shape != Some("circle") => RadialSize::Radii(radius(x)?, radius(y)?),
            [r] if shape != Some("ellipse") => {
                let r @ Length::Px(_) = radius(r)? else {
                    return None;
                };
                RadialSize::Radii(r, r)
            }
            _ => return None,
        };
        Some(GradientKind::Radial { center, size })
    }

    fn gradient_length(&self, s: &str) -> Option<Length> {
        let number = |n: &str| n.parse::<f64>().ok().filter(|n| n.is_finite());
        if let Some(n) = s.strip_suffix('%') {
            return number(n).map(Length::Percent);
        }
        let px = if let Some(n) = s.strip_suffix("px") {
            number(n)?
        } else if let Some(n) = s.strip_suffix("rem") {
            number(n)? * 16.0
        } else if let Some(n) = s.strip_suffix("em") {
            number(n)? * self.st.font_size
        } else if s == "0" {
            0.0
        } else {
            return None;
        };
        px.is_finite().then_some(Length::Px(px))
    }

    fn stop_position(&self, s: &str, c: Rgba) -> Option<GradientStop> {
        let (pos, px) = match self.gradient_length(s.trim())? {
            Length::Percent(n) => (n / 100.0, None),
            Length::Px(n) => (-1.0, Some(n)),
            Length::Auto => return None,
        };
        Some(GradientStop { c, pos, px })
    }

    fn box_shadow(&mut self, v: &Value) {
        let Some(s) = v.as_str() else {
            self.bad_value("boxShadow", v);
            return;
        };
        if s.trim() == "none" {
            return;
        }
        let fs = self.st.font_size;
        for layer in split_args(s) {
            let mut c = Rgba::BLACK;
            let mut lens = Vec::new();
            for part in split_spaces(layer) {
                if part == "inset" {
                    self.bad("boxShadow", "inset");
                    return;
                }
                if let Some(col) = parse_color(part) {
                    c = col;
                    continue;
                }
                match self.length_str("boxShadow", part, fs) {
                    Some(Length::Px(n)) => lens.push(n),
                    _ => return,
                }
            }
            if !(2..=4).contains(&lens.len()) {
                self.bad("boxShadow", layer);
                return;
            }
            self.st.shadows.push(Shadow {
                x: lens[0],
                y: lens[1],
                blur: lens.get(2).copied().unwrap_or(0.0),
                spread: lens.get(3).copied().unwrap_or(0.0),
                c,
            });
        }
    }
}

/// Places every stop on a gradient line `length` pixels long: pixel
/// positions become fractions, unplaced stops spread evenly between their
/// neighbours, and a stop placed before the previous one moves up to it
/// (CSS), so two stops at one position make a hard edge.
pub(crate) fn resolve_stops(input: &[GradientStop], length: f64) -> Vec<GradientStop> {
    let length = length.max(1.0);
    let mut stops: Vec<GradientStop> = input
        .iter()
        .map(|s| GradientStop {
            pos: s.px.map_or(s.pos, |px| px / length),
            ..*s
        })
        .collect();
    let last = stops.len() - 1;
    if stops[0].pos < 0.0 {
        stops[0].pos = 0.0;
    }
    if stops[last].pos < 0.0 {
        stops[last].pos = 1.0;
    }
    let mut max_pos = stops[0].pos;
    for s in stops.iter_mut().skip(1) {
        if s.pos < 0.0 {
            continue;
        }
        s.pos = s.pos.max(max_pos);
        max_pos = s.pos;
    }
    let mut i = 1;
    while i < last {
        if stops[i].pos >= 0.0 {
            i += 1;
            continue;
        }
        let mut j = i;
        while stops[j].pos < 0.0 {
            j += 1;
        }
        let (lo, hi) = (stops[i - 1].pos, stops[j].pos);
        for k in i..j {
            stops[k].pos = lo + (hi - lo) * (k - i + 1) as f64 / (j - i + 1) as f64;
        }
        i = j;
    }
    stops
}
