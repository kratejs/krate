//! React DOM's rules for writing props as HTML.
//!
//! These follow react-dom/server (React 19): which props become which
//! attributes, how values are stringified, booleans, URLs, `style`, void
//! elements and raw-text elements. The static serializer and the lowering
//! both use them, and dynamic attributes keep their [`AttrRule`] so that
//! hydration codegen applies the same rule in the browser.

use std::borrow::Cow;

use krate_eval::number_to_string;

/// How a prop's value is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrRule {
    /// Strings and numbers are written; booleans and functions omit it.
    String,
    /// Written as `name=""` when truthy.
    Boolean,
    /// `true` writes `name=""`, `false` omits it, anything else is a string
    /// (`capture`, `download`).
    Overloaded,
    /// Like String, then sanitized as a URL (`src`, `href`, `action`).
    Url,
    /// `src` and `href`: like Url, and an empty string omits it.
    UrlNonEmpty,
    /// Written when the value is a number >= 1 (`cols`, `rows`, `size`,
    /// `span`).
    PositiveNumber,
    /// Written when the value is numeric (`rowSpan`, `start`).
    Numeric,
    /// Every value but a function is stringified, booleans included
    /// (`contentEditable`, `draggable`, `value`, ...).
    Enumerated,
    /// A style object.
    Style,
    /// The default: booleans are written only for `data-*` and `aria-*`.
    Default,
    /// Attributes of custom elements: `true` writes "", `false`, objects
    /// and functions omit it.
    Custom,
}

/// A primitive view of a prop value, as React's attribute code sees it.
#[derive(Clone, Debug, PartialEq)]
pub enum PropInput {
    /// null or undefined: React skips the prop before any rule runs.
    Nullish,
    Bool(bool),
    Number(f64),
    /// A string, or the ToString of an object.
    Str(String),
    /// An object other than a function; `string` is its ToString.
    Object {
        string: String,
    },
    Function,
}

impl PropInput {
    fn string(&self) -> Cow<'_, str> {
        match self {
            PropInput::Nullish => Cow::Borrowed(""),
            PropInput::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
            PropInput::Number(n) => Cow::Owned(number_to_string(*n)),
            PropInput::Str(s) | PropInput::Object { string: s } => Cow::Borrowed(s),
            PropInput::Function => Cow::Borrowed(""),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            PropInput::Nullish => false,
            PropInput::Bool(b) => *b,
            PropInput::Number(n) => !(n.is_nan() || *n == 0.0),
            PropInput::Str(s) => !s.is_empty(),
            PropInput::Object { .. } | PropInput::Function => true,
        }
    }

    /// ToNumber.
    fn number(&self) -> f64 {
        match self {
            PropInput::Nullish => f64::NAN,
            PropInput::Bool(b) => f64::from(u8::from(*b)),
            PropInput::Number(n) => *n,
            PropInput::Str(s) | PropInput::Object { string: s } => string_to_number(s),
            PropInput::Function => f64::NAN,
        }
    }
}

/// JavaScript StringToNumber for decimal and the 0x/0o/0b forms.
pub fn string_to_number(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(d) = t.strip_prefix(prefix) {
            if d.is_empty() || !d.chars().all(|c| c.is_digit(radix)) {
                return f64::NAN;
            }
            return d.chars().fold(0.0, |acc, c| {
                acc * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
            });
        }
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let valid = t
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    if !valid || t.contains("inf") {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// JavaScript's String.prototype.trim (WhiteSpace and LineTerminator).
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Whether a tag is a custom element (React treats any tag with a dash as
/// one).
pub fn is_custom_element(tag: &str) -> bool {
    tag.contains('-')
}

/// Elements without content or end tag.
pub fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
            | "menuitem"
    )
}

/// Elements whose content is text only (raw text or escapable raw text):
/// markup and comments inside them are text.
pub fn is_text_only(tag: &str) -> bool {
    matches!(
        tag,
        "textarea" | "title" | "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes"
    )
}

/// Elements whose HTML parser drops a leading newline, so React writes an
/// extra one when the content starts with a newline.
pub fn drops_leading_newline(tag: &str) -> bool {
    matches!(tag, "pre" | "listing" | "textarea")
}

/// Props that never become attributes on any element. Events are handled
/// separately; `key` is the element key.
pub fn is_reserved_prop(name: &str) -> bool {
    matches!(
        name,
        "children"
            | "dangerouslySetInnerHTML"
            | "key"
            | "ref"
            | "suppressContentEditableWarning"
            | "suppressHydrationWarning"
            | "innerHTML"
    )
}

/// Whether a prop is an event handler React drops from the markup.
pub fn is_event_prop(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() > 2
        && b[2].is_ascii_alphabetic()
        && (b[0] == b'o' || b[0] == b'O')
        && (b[1] == b'n' || b[1] == b'N')
}

/// The attribute name and rule for a prop on an element, or None when the
/// prop never produces an attribute.
pub fn attr_spec(tag: &str, prop: &str) -> Option<(Cow<'static, str>, AttrRule)> {
    if is_event_prop(prop) {
        return None;
    }
    if is_custom_element(tag) {
        return match prop {
            "style" => Some((Cow::Borrowed("style"), AttrRule::Style)),
            "suppressContentEditableWarning"
            | "suppressHydrationWarning"
            | "ref"
            | "children"
            | "dangerouslySetInnerHTML"
            | "key" => None,
            "className" => Some((Cow::Borrowed("class"), AttrRule::Custom)),
            _ if is_attribute_name_safe(prop) => {
                Some((Cow::Owned(prop.to_owned()), AttrRule::Custom))
            }
            _ => None,
        };
    }
    let fixed = |n: &'static str, r| Some((Cow::Borrowed(n), r));
    match prop {
        "children" | "dangerouslySetInnerHTML" | "key" => None,
        "className" => fixed("class", AttrRule::String),
        "tabIndex" => fixed("tabindex", AttrRule::String),
        "dir" | "role" | "viewBox" | "width" | "height" => {
            Some((Cow::Owned(prop.to_owned()), AttrRule::String))
        }
        "style" => fixed("style", AttrRule::Style),
        "src" | "href" => Some((Cow::Owned(prop.to_owned()), AttrRule::UrlNonEmpty)),
        "action" | "formAction" => Some((Cow::Owned(prop.to_owned()), AttrRule::Url)),
        "defaultValue"
        | "defaultChecked"
        | "innerHTML"
        | "suppressContentEditableWarning"
        | "suppressHydrationWarning"
        | "ref" => None,
        "autoFocus" | "multiple" | "muted" => {
            Some((Cow::Owned(prop.to_ascii_lowercase()), AttrRule::Boolean))
        }
        "xlinkHref" => fixed("xlink:href", AttrRule::Url),
        "contentEditable"
        | "spellCheck"
        | "draggable"
        | "value"
        | "autoReverse"
        | "externalResourcesRequired"
        | "focusable"
        | "preserveAlpha" => Some((Cow::Owned(prop.to_owned()), AttrRule::Enumerated)),
        "inert"
        | "allowFullScreen"
        | "async"
        | "autoPlay"
        | "controls"
        | "default"
        | "defer"
        | "disabled"
        | "disablePictureInPicture"
        | "disableRemotePlayback"
        | "formNoValidate"
        | "hidden"
        | "loop"
        | "noModule"
        | "noValidate"
        | "open"
        | "playsInline"
        | "readOnly"
        | "required"
        | "reversed"
        | "scoped"
        | "seamless"
        | "itemScope" => Some((Cow::Owned(prop.to_owned()), AttrRule::Boolean)),
        "capture" | "download" => Some((Cow::Owned(prop.to_owned()), AttrRule::Overloaded)),
        "cols" | "rows" | "size" | "span" => {
            Some((Cow::Owned(prop.to_owned()), AttrRule::PositiveNumber))
        }
        "rowSpan" | "start" => Some((Cow::Owned(prop.to_owned()), AttrRule::Numeric)),
        "xlinkActuate" => fixed("xlink:actuate", AttrRule::String),
        "xlinkArcrole" => fixed("xlink:arcrole", AttrRule::String),
        "xlinkRole" => fixed("xlink:role", AttrRule::String),
        "xlinkShow" => fixed("xlink:show", AttrRule::String),
        "xlinkTitle" => fixed("xlink:title", AttrRule::String),
        "xlinkType" => fixed("xlink:type", AttrRule::String),
        "xmlBase" => fixed("xml:base", AttrRule::String),
        "xmlLang" => fixed("xml:lang", AttrRule::String),
        "xmlSpace" => fixed("xml:space", AttrRule::String),
        _ => {
            let name = alias(prop).unwrap_or(prop);
            if !is_attribute_name_safe(name) {
                return None;
            }
            Some((Cow::Owned(name.to_owned()), AttrRule::Default))
        }
    }
}

/// The attribute value a rule writes for a value (not escaped), or None
/// when the attribute is omitted. Nullish values are always omitted.
/// Style objects are handled by [`style_string`].
pub fn attr_value(name: &str, rule: AttrRule, v: &PropInput) -> Option<String> {
    if matches!(v, PropInput::Nullish) {
        return None;
    }
    let is_fn = matches!(v, PropInput::Function);
    let is_bool = matches!(v, PropInput::Bool(_));
    match rule {
        AttrRule::String => (!is_fn && !is_bool).then(|| v.string().into_owned()),
        AttrRule::Boolean => (v.truthy() && !is_fn).then(String::new),
        AttrRule::Overloaded => match v {
            PropInput::Bool(true) => Some(String::new()),
            PropInput::Bool(false) | PropInput::Function => None,
            _ => Some(v.string().into_owned()),
        },
        AttrRule::UrlNonEmpty if matches!(v, PropInput::Str(s) if s.is_empty()) => None,
        AttrRule::Url | AttrRule::UrlNonEmpty => {
            (!is_fn && !is_bool).then(|| sanitize_url(&v.string()).into_owned())
        }
        AttrRule::PositiveNumber => {
            let n = v.number();
            (!is_fn && !n.is_nan() && n >= 1.0).then(|| v.string().into_owned())
        }
        AttrRule::Numeric => (!is_fn && !v.number().is_nan()).then(|| v.string().into_owned()),
        AttrRule::Enumerated => (!is_fn).then(|| v.string().into_owned()),
        AttrRule::Style => match v {
            PropInput::Str(s) => Some(s.clone()),
            _ => None,
        },
        AttrRule::Default => {
            if is_fn {
                return None;
            }
            if is_bool {
                let prefix: String = name
                    .chars()
                    .take(5)
                    .collect::<String>()
                    .to_ascii_lowercase();
                if prefix != "data-" && prefix != "aria-" {
                    return None;
                }
            }
            Some(v.string().into_owned())
        }
        AttrRule::Custom => match v {
            PropInput::Function | PropInput::Bool(false) | PropInput::Object { .. } => None,
            PropInput::Bool(true) => Some(String::new()),
            _ => Some(v.string().into_owned()),
        },
    }
}

/// One entry of a style object.
#[derive(Clone, Debug, PartialEq)]
pub enum StyleValue {
    /// null, undefined, booleans and "": the declaration is skipped.
    Skip,
    Number(f64),
    /// A string, or the ToString of another value.
    Str(String),
}

/// The `style` attribute React writes for a style object (not escaped),
/// or None when every declaration is skipped.
pub fn style_string(entries: &[(String, StyleValue)]) -> Option<String> {
    let mut out = String::new();
    for (name, value) in entries {
        let value = match value {
            StyleValue::Skip => continue,
            StyleValue::Str(s) if s.is_empty() => continue,
            v => v,
        };
        let (name, value) = if name.starts_with("--") {
            let v = match value {
                StyleValue::Number(n) => number_to_string(*n),
                StyleValue::Str(s) => js_trim(s).to_owned(),
                StyleValue::Skip => continue,
            };
            (name.clone(), v)
        } else {
            let v = match value {
                StyleValue::Number(n) => {
                    if *n == 0.0 || is_unitless(name) {
                        number_to_string(*n)
                    } else {
                        format!("{}px", number_to_string(*n))
                    }
                }
                StyleValue::Str(s) => js_trim(s).to_owned(),
                StyleValue::Skip => continue,
            };
            (hyphenate_style_name(name), v)
        };
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(&name);
        out.push(':');
        out.push_str(&value);
    }
    (!out.is_empty()).then_some(out)
}

/// `fontSize` to `font-size`, `msTransform` to `-ms-transform`.
pub fn hyphenate_style_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.extend(c.to_lowercase());
    }
    if let Some(rest) = out.strip_prefix("ms-") {
        return format!("-ms-{rest}");
    }
    out
}

/// CSS properties whose numbers take no `px`.
pub fn is_unitless(name: &str) -> bool {
    matches!(
        name,
        "animationIterationCount"
            | "aspectRatio"
            | "borderImageOutset"
            | "borderImageSlice"
            | "borderImageWidth"
            | "boxFlex"
            | "boxFlexGroup"
            | "boxOrdinalGroup"
            | "columnCount"
            | "columns"
            | "flex"
            | "flexGrow"
            | "flexPositive"
            | "flexShrink"
            | "flexNegative"
            | "flexOrder"
            | "gridArea"
            | "gridRow"
            | "gridRowEnd"
            | "gridRowSpan"
            | "gridRowStart"
            | "gridColumn"
            | "gridColumnEnd"
            | "gridColumnSpan"
            | "gridColumnStart"
            | "fontWeight"
            | "lineClamp"
            | "lineHeight"
            | "opacity"
            | "order"
            | "orphans"
            | "scale"
            | "tabSize"
            | "widows"
            | "zIndex"
            | "zoom"
            | "fillOpacity"
            | "floodOpacity"
            | "stopOpacity"
            | "strokeDasharray"
            | "strokeDashoffset"
            | "strokeMiterlimit"
            | "strokeOpacity"
            | "strokeWidth"
            | "MozAnimationIterationCount"
            | "MozBoxFlex"
            | "MozBoxFlexGroup"
            | "MozLineClamp"
            | "msAnimationIterationCount"
            | "msFlex"
            | "msZoom"
            | "msFlexGrow"
            | "msFlexNegative"
            | "msFlexOrder"
            | "msFlexPositive"
            | "msFlexShrink"
            | "msGridColumn"
            | "msGridColumnSpan"
            | "msGridRow"
            | "msGridRowSpan"
            | "WebkitAnimationIterationCount"
            | "WebkitBoxFlex"
            | "WebKitBoxFlexGroup"
            | "WebkitBoxOrdinalGroup"
            | "WebkitColumnCount"
            | "WebkitColumns"
            | "WebkitFlex"
            | "WebkitFlexGrow"
            | "WebkitFlexPositive"
            | "WebkitFlexShrink"
            | "WebkitLineClamp"
    )
}

/// The URL React writes: `javascript:` URLs are replaced by one that
/// throws.
pub fn sanitize_url(url: &str) -> Cow<'_, str> {
    if is_javascript_url(url) {
        Cow::Borrowed(
            "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')",
        )
    } else {
        Cow::Borrowed(url)
    }
}

/// React's isJavaScriptProtocol: leading C0 controls and spaces, then
/// "javascript:" with tabs and newlines allowed between the letters,
/// case-insensitive.
fn is_javascript_url(url: &str) -> bool {
    let mut chars = url.chars().peekable();
    while chars
        .peek()
        .is_some_and(|c| (*c as u32) <= 0x1f || *c == ' ')
    {
        chars.next();
    }
    let word = "javascript";
    for (i, want) in word.chars().enumerate() {
        if i > 0 {
            while chars
                .peek()
                .is_some_and(|c| matches!(c, '\r' | '\n' | '\t'))
            {
                chars.next();
            }
        }
        match chars.next() {
            Some(c) if c.eq_ignore_ascii_case(&want) => {}
            _ => return false,
        }
    }
    while chars
        .peek()
        .is_some_and(|c| matches!(c, '\r' | '\n' | '\t'))
    {
        chars.next();
    }
    chars.next() == Some(':')
}

/// React's VALID_ATTRIBUTE_NAME_REGEX.
pub fn is_attribute_name_safe(name: &str) -> bool {
    fn start(c: char) -> bool {
        matches!(c,
            ':' | 'A'..='Z' | '_' | 'a'..='z'
            | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
            | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
            | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}')
    }
    fn rest(c: char) -> bool {
        start(c)
            || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
    }
    let mut it = name.chars();
    it.next().is_some_and(start) && it.all(rest)
}

/// Whether a tag name is one React accepts.
pub fn is_valid_tag(tag: &str) -> bool {
    let mut it = tag.chars();
    it.next().is_some_and(|c| c.is_ascii_alphabetic())
        && it.all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-'))
}

/// The HTML attribute name of a JSX prop through React's aliases
/// (`htmlFor` is `for`), or the prop itself.
pub fn aliased_attr_name(prop: &str) -> &str {
    alias(prop).unwrap_or(prop)
}

/// React's attribute aliases (camelCase SVG presentation attributes and a
/// few HTML ones).
fn alias(prop: &str) -> Option<&'static str> {
    Some(match prop {
        "acceptCharset" => "accept-charset",
        "htmlFor" => "for",
        "httpEquiv" => "http-equiv",
        "crossOrigin" => "crossorigin",
        "accentHeight" => "accent-height",
        "alignmentBaseline" => "alignment-baseline",
        "arabicForm" => "arabic-form",
        "baselineShift" => "baseline-shift",
        "capHeight" => "cap-height",
        "clipPath" => "clip-path",
        "clipRule" => "clip-rule",
        "colorInterpolation" => "color-interpolation",
        "colorInterpolationFilters" => "color-interpolation-filters",
        "colorProfile" => "color-profile",
        "colorRendering" => "color-rendering",
        "dominantBaseline" => "dominant-baseline",
        "enableBackground" => "enable-background",
        "fillOpacity" => "fill-opacity",
        "fillRule" => "fill-rule",
        "floodColor" => "flood-color",
        "floodOpacity" => "flood-opacity",
        "fontFamily" => "font-family",
        "fontSize" => "font-size",
        "fontSizeAdjust" => "font-size-adjust",
        "fontStretch" => "font-stretch",
        "fontStyle" => "font-style",
        "fontVariant" => "font-variant",
        "fontWeight" => "font-weight",
        "glyphName" => "glyph-name",
        "glyphOrientationHorizontal" => "glyph-orientation-horizontal",
        "glyphOrientationVertical" => "glyph-orientation-vertical",
        "horizAdvX" => "horiz-adv-x",
        "horizOriginX" => "horiz-origin-x",
        "imageRendering" => "image-rendering",
        "letterSpacing" => "letter-spacing",
        "lightingColor" => "lighting-color",
        "markerEnd" => "marker-end",
        "markerMid" => "marker-mid",
        "markerStart" => "marker-start",
        "overlinePosition" => "overline-position",
        "overlineThickness" => "overline-thickness",
        "paintOrder" => "paint-order",
        "panose-1" => "panose-1",
        "pointerEvents" => "pointer-events",
        "renderingIntent" => "rendering-intent",
        "shapeRendering" => "shape-rendering",
        "stopColor" => "stop-color",
        "stopOpacity" => "stop-opacity",
        "strikethroughPosition" => "strikethrough-position",
        "strikethroughThickness" => "strikethrough-thickness",
        "strokeDasharray" => "stroke-dasharray",
        "strokeDashoffset" => "stroke-dashoffset",
        "strokeLinecap" => "stroke-linecap",
        "strokeLinejoin" => "stroke-linejoin",
        "strokeMiterlimit" => "stroke-miterlimit",
        "strokeOpacity" => "stroke-opacity",
        "strokeWidth" => "stroke-width",
        "textAnchor" => "text-anchor",
        "textDecoration" => "text-decoration",
        "textRendering" => "text-rendering",
        "transformOrigin" => "transform-origin",
        "underlinePosition" => "underline-position",
        "underlineThickness" => "underline-thickness",
        "unicodeBidi" => "unicode-bidi",
        "unicodeRange" => "unicode-range",
        "unitsPerEm" => "units-per-em",
        "vAlphabetic" => "v-alphabetic",
        "vHanging" => "v-hanging",
        "vIdeographic" => "v-ideographic",
        "vMathematical" => "v-mathematical",
        "vectorEffect" => "vector-effect",
        "vertAdvY" => "vert-adv-y",
        "vertOriginX" => "vert-origin-x",
        "vertOriginY" => "vert-origin-y",
        "wordSpacing" => "word-spacing",
        "writingMode" => "writing-mode",
        "xmlnsXlink" => "xmlns:xlink",
        "xHeight" => "x-height",
        _ => return None,
    })
}

/// Script content as React writes it: `<script` and `</script` cannot
/// close the element.
pub fn script_text(s: &str) -> String {
    replace_tag_open(s, "script", "\\u0073", "\\u0053")
}

/// Style content as React writes it.
pub fn style_text(s: &str) -> String {
    replace_tag_open(s, "style", "\\73 ", "\\53 ")
}

/// Replaces the first letter of `<tag` / `</tag` (any case) with an
/// escape, as React's scriptRegex and styleRegex do.
fn replace_tag_open(s: &str, tag: &str, lower: &str, upper: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let start = if bytes.get(i + 1) == Some(&b'/') {
                i + 2
            } else {
                i + 1
            };
            if bytes.len() >= start + tag.len()
                && bytes[start..start + tag.len()].eq_ignore_ascii_case(tag.as_bytes())
            {
                out.push_str(&s[last..start]);
                out.push_str(if bytes[start] == b's' { lower } else { upper });
                last = start + 1;
                i = start + 1;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_names_and_units() {
        assert_eq!(hyphenate_style_name("msTransform"), "-ms-transform");
        assert_eq!(
            hyphenate_style_name("WebkitTransition"),
            "-webkit-transition"
        );
        assert_eq!(hyphenate_style_name("fontSize"), "font-size");
        let s = style_string(&[
            ("fontSize".into(), StyleValue::Number(12.0)),
            ("zIndex".into(), StyleValue::Number(2.0)),
            ("margin".into(), StyleValue::Number(0.0)),
            ("color".into(), StyleValue::Skip),
            ("--gap".into(), StyleValue::Str(" 4px ".into())),
        ]);
        assert_eq!(
            s.as_deref(),
            Some("font-size:12px;z-index:2;margin:0;--gap:4px")
        );
    }

    #[test]
    fn urls_and_script_text() {
        assert!(is_javascript_url(" \tjava\nscript:alert(1)"));
        assert!(is_javascript_url("JAVASCRIPT:x"));
        assert!(!is_javascript_url("https://x"));
        assert_eq!(
            script_text("a</script><SCRIPT>"),
            "a</\\u0073cript><\\u0053CRIPT>"
        );
        assert_eq!(style_text("</style>"), "</\\73 tyle>");
    }

    #[test]
    fn rejects_invalid_spread_attribute_names() {
        for tag in ["div", "my-tag"] {
            for name in ["x onclick", "x=\"y", "a/b"] {
                assert!(attr_spec(tag, name).is_none());
            }
            assert!(attr_spec(tag, "data-é").is_some());
        }
    }

    #[test]
    fn attribute_rules() {
        let v = |s: &str| PropInput::Str(s.into());
        assert_eq!(
            attr_spec("div", "className").map(|(n, _)| n),
            Some("class".into())
        );
        assert_eq!(attr_spec("div", "onClick"), None);
        let (n, r) = attr_spec("div", "data-x").expect("data");
        assert_eq!(
            attr_value(&n, r, &PropInput::Bool(false)).as_deref(),
            Some("false")
        );
        let (n, r) = attr_spec("div", "title").expect("title");
        assert_eq!(attr_value(&n, r, &PropInput::Bool(true)), None);
        let (n, r) = attr_spec("img", "src").expect("src");
        assert_eq!(attr_value(&n, r, &v("")), None);
        let (n, r) = attr_spec("td", "rowSpan").expect("rowSpan");
        assert_eq!(attr_value(&n, r, &v("x")), None);
        assert_eq!(
            attr_value(&n, r, &PropInput::Number(2.0)).as_deref(),
            Some("2")
        );
    }
}
