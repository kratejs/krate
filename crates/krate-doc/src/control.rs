//! A line protocol for driving a document without a pointer or a keyboard:
//! one command per line, one reply line starting with `ok` or `err`. The
//! viewers read it from standard input; tests call `exec` directly.
//!
//! ```text
//! click X Y | click SELECTOR      press and release
//! rclick X Y | rclick SELECTOR    press and release of the secondary button
//! move X Y | move SELECTOR        pointer move
//! down X Y | up X Y               press, release
//! type TEXT                       the rest of the line, key by key
//! mouse down|up|move X Y BUTTON MODS   one event, numbers as in the DOM
//! keydown KEY | keyup KEY
//! key [shift+][ctrl+][alt+]NAME   DOM key name: Tab, Enter, ArrowLeft, a
//! scroll DX DY [X Y | SELECTOR]   wheel, CSS pixels, at a point
//! scrollto X Y                    viewport scroll offset
//! text SELECTOR                   text content, JSON string
//! rect SELECTOR                   x y width height in the viewport
//! value SELECTOR | checked SELECTOR | style SELECTOR PROPERTY | attr SELECTOR NAME
//! scrolltop SELECTOR               scroll offset of a scroll container: x y
//! ax                              the accessibility tree, JSON
//! focused | hovered | scrollpos | size | page
//! resize W H | scheme light|dark
//! set-text SELECTOR TEXT | set-attr SELECTOR NAME VALUE | toggle-class SELECTOR CLASS
//! settle                          finite animations and transitions at their end
//! png PATH                        the document's own raster of the viewport
//! ```
//!
//! Coordinates are CSS pixels in the viewport. A selector is taken as
//! written, spaces and quotes included, up to the end of the line or to the
//! last word where a name follows it; only in `set-text` and `set-attr`,
//! where free text follows, a selector with spaces goes in double quotes.
//! `type` takes everything after its one separating space.

use crate::{
    json_str, Button, ClassMode, Doc, NodeId, Scheme, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT,
};

pub enum Reply {
    Ok(String),
    Err(String),
    /// Not a document command; the window may know it.
    Unknown,
}

impl Reply {
    pub fn line(&self) -> String {
        match self {
            Reply::Ok(s) if s.is_empty() => "ok".to_string(),
            Reply::Ok(s) => format!("ok {s}"),
            Reply::Err(s) => format!("err {s}"),
            Reply::Unknown => "err unknown command".to_string(),
        }
    }
}

/// Splits a line into words; double quotes keep spaces together.
pub fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => {
                current.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(current);
    }
    out
}

/// A key name with modifiers, `shift+Tab`, as modifier bits and the key.
pub fn parse_key(spec: &str) -> (u32, String) {
    let mut mods = 0;
    let mut rest = spec;
    loop {
        let lower = rest.to_ascii_lowercase();
        let (bit, len) = if lower.starts_with("shift+") {
            (MOD_SHIFT, 6)
        } else if lower.starts_with("ctrl+") {
            (MOD_CTRL, 5)
        } else if lower.starts_with("alt+") {
            (MOD_ALT, 4)
        } else if lower.starts_with("meta+") {
            (MOD_META, 5)
        } else {
            break;
        };
        // A lone "+" after the modifiers is the key itself.
        if rest.len() == len {
            break;
        }
        mods |= bit;
        rest = &rest[len..];
    }
    let key = if rest.eq_ignore_ascii_case("space") {
        " ".to_string()
    } else {
        rest.to_string()
    };
    (mods, key)
}

fn node(doc: &Doc, selector: &str) -> Result<NodeId, String> {
    doc.select(selector)
        .ok_or_else(|| format!("no element matches {selector}"))
}

/// The point a command names: two numbers, or the centre of the first
/// element matching a selector. In viewport coordinates.
pub fn point(doc: &Doc, target: &str) -> Result<(f32, f32), String> {
    let target = target.trim();
    if let Some((x, y)) = target.split_once(char::is_whitespace) {
        if let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.trim().parse::<f32>()) {
            return Ok((x, y));
        }
    }
    if target.is_empty() {
        return Err("expected X Y or a selector".to_string());
    }
    let id = node(doc, target)?;
    let r = doc.rect(id).ok_or_else(|| format!("{target} has no box"))?;
    let (sx, sy) = doc.viewport_scroll();
    Ok((
        (r[0] + r[2] / 2.0 - sx) as f32,
        (r[1] + r[3] / 2.0 - sy) as f32,
    ))
}

/// Splits `SELECTOR NAME` at the last space.
pub fn selector_and_name(rest: &str) -> Option<(&str, &str)> {
    let (selector, name) = rest.trim().rsplit_once(char::is_whitespace)?;
    Some((selector.trim_end(), name))
}

/// Splits the first `n` words off a line; the rest is returned as written.
pub fn leading_words(rest: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut words = Vec::with_capacity(n);
    let mut rest = rest.trim_start();
    for _ in 0..n {
        if rest.is_empty() {
            return None;
        }
        let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        words.push(word);
        rest = tail.trim_start();
    }
    Some((words, rest))
}

/// `tag#id.class` of an element, for replies.
pub fn describe(doc: &Doc, id: Option<NodeId>) -> String {
    let Some(el) = id
        .and_then(|id| doc.inner().get_node(id))
        .and_then(|n| n.element_data())
    else {
        return "none".to_string();
    };
    let mut out = el.name.local.to_string();
    for a in el.attrs() {
        match &*a.name.local {
            "id" if !a.value.is_empty() => out = format!("{out}#{}", a.value),
            "class" => {
                for c in a.value.split_ascii_whitespace() {
                    out.push('.');
                    out.push_str(c);
                }
            }
            _ => {}
        }
    }
    out
}

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("not a number: {s}"))
}

/// Runs one command against the document.
pub fn exec(doc: &mut Doc, line: &str) -> Reply {
    let line = line.trim_start();
    let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let command = command.trim_end();
    match run(doc, command, rest) {
        Ok(Some(reply)) => Reply::Ok(reply),
        Ok(None) => Reply::Unknown,
        Err(message) => Reply::Err(message),
    }
}

fn run(doc: &mut Doc, command: &str, raw: &str) -> Result<Option<String>, String> {
    let ok = Ok(Some(String::new()));
    // What follows the command, as written but for the space around it.
    let rest = raw.trim();
    let args = words(rest);
    doc.resolve();
    match command {
        "click" | "rclick" | "move" | "down" | "up" => {
            let (x, y) = point(doc, rest)?;
            match command {
                "click" => doc.click_at(x, y),
                "rclick" => {
                    doc.pointer_move(x, y, 0);
                    doc.pointer_down(x, y, Button::Secondary, 0);
                    doc.pointer_up(x, y, Button::Secondary, 0);
                }
                "move" => doc.pointer_move(x, y, 0),
                "down" => {
                    doc.pointer_move(x, y, 0);
                    doc.pointer_down(x, y, Button::Main, 0)
                }
                _ => doc.pointer_up(x, y, Button::Main, 0),
            }
            doc.resolve();
            ok
        }
        // mouse down|up|move X Y BUTTON MODS, as DOM numbers and `MOD_` bits
        "mouse" => {
            let [kind, x, y, button, mods] = &args[..] else {
                return Err("expected down|up|move X Y BUTTON MODS".to_string());
            };
            let (x, y, mods) = (num(x)?, num(y)?, num(mods)?);
            let button = match num::<u8>(button)? {
                0 => Button::Main,
                1 => Button::Auxiliary,
                _ => Button::Secondary,
            };
            match kind.as_str() {
                "move" => doc.pointer_move(x, y, mods),
                "down" => doc.pointer_down(x, y, button, mods),
                _ => doc.pointer_up(x, y, button, mods),
            }
            doc.resolve();
            ok
        }
        "keydown" | "keyup" => {
            let (mods, key) = parse_key(args.first().ok_or("expected a key name")?);
            if command == "keydown" {
                doc.key_down(&key, mods, false);
            } else {
                doc.key_up(&key, mods);
            }
            doc.resolve();
            ok
        }
        "type" => {
            for c in raw.trim_end_matches(['\r', '\n']).chars() {
                let key = c.to_string();
                doc.key_down(&key, 0, false);
                doc.key_up(&key, 0);
            }
            doc.resolve();
            ok
        }
        "key" => {
            let spec = args.first().ok_or("expected a key name")?;
            let (mods, key) = parse_key(spec);
            doc.key_down(&key, mods, false);
            doc.key_up(&key, mods);
            doc.resolve();
            ok
        }
        "scroll" => {
            let (delta, target) = leading_words(rest, 2).ok_or("expected DX DY")?;
            let (dx, dy): (f64, f64) = (num(delta[0])?, num(delta[1])?);
            let (x, y) = if target.is_empty() {
                let (w, h) = doc.viewport();
                (w as f32 / 2.0, h as f32 / 2.0)
            } else {
                point(doc, target)?
            };
            doc.wheel(x, y, dx, dy, false, false, 0);
            doc.resolve();
            ok
        }
        "scrollto" => {
            if args.len() != 2 {
                return Err("expected X Y".to_string());
            }
            doc.scroll_viewport_to(num(&args[0])?, num(&args[1])?);
            doc.request_redraw();
            ok
        }
        "scrollpos" => {
            let (x, y) = doc.viewport_scroll();
            Ok(Some(format!("{x} {y}")))
        }
        "size" => {
            let (w, h) = doc.viewport();
            let (pw, ph) = doc.page_size();
            Ok(Some(format!("{w} {h} {pw} {ph} {}", doc.scale())))
        }
        "page" => {
            // The page of the document's URL: a script may have moved it
            // (the router's `pushState`) without loading another file.
            let (root, page) = doc.location();
            let url = doc.inner().base_url().to_string();
            Ok(Some(
                crate::resolve_page(root, &url).unwrap_or_else(|| page.to_string()),
            ))
        }
        "text" | "value" | "checked" | "rect" | "scrolltop" => {
            if rest.is_empty() {
                return Err("expected a selector".to_string());
            }
            let id = node(doc, rest)?;
            Ok(Some(match command {
                "text" => {
                    let mut out = String::new();
                    json_str(&doc.text_content(id), &mut out);
                    out
                }
                "value" => {
                    let mut out = String::new();
                    json_str(&doc.value(id).ok_or("not a text field")?, &mut out);
                    out
                }
                "checked" => doc
                    .checked(id)
                    .ok_or("not a checkbox or radio button")?
                    .to_string(),
                "scrolltop" => {
                    let (x, y) = doc.scroll_offset(id);
                    format!("{x} {y}")
                }
                _ => {
                    let r = doc.rect(id).ok_or("no box")?;
                    let (sx, sy) = doc.viewport_scroll();
                    format!("{} {} {} {}", r[0] - sx, r[1] - sy, r[2], r[3])
                }
            }))
        }
        "style" | "attr" | "toggle-class" => {
            let (selector, name) =
                selector_and_name(rest).ok_or("expected a selector and a name")?;
            let id = node(doc, selector)?;
            let mut out = String::new();
            match command {
                "style" => json_str(&doc.style(id, name), &mut out),
                "attr" => match doc.attribute(id, name) {
                    Some(value) => json_str(&value, &mut out),
                    None => out.push_str("null"),
                },
                _ => {
                    out = doc.toggle_class(id, name, ClassMode::Toggle).to_string();
                    doc.resolve();
                    doc.request_redraw();
                }
            }
            Ok(Some(out))
        }
        "ax" => {
            doc.resolve();
            let tree = crate::ax::Tree::new(doc);
            let json = tree.json();
            tree.end(doc);
            Ok(Some(json))
        }
        "focused" => Ok(Some(describe(doc, doc.focused()))),
        "hovered" => Ok(Some(describe(doc, doc.hovered()))),
        "resize" => {
            let [w, h] = &args[..] else {
                return Err("expected W H".to_string());
            };
            doc.set_viewport(num(w)?, num(h)?);
            doc.resolve();
            doc.request_redraw();
            ok
        }
        "scheme" => {
            let scheme = match args.first().map(String::as_str) {
                Some("light") => Scheme::Light,
                Some("dark") => Scheme::Dark,
                _ => return Err("expected light or dark".to_string()),
            };
            doc.set_scheme(scheme);
            doc.resolve();
            doc.request_redraw();
            ok
        }
        "set-text" => {
            let selector = args.first().ok_or("expected a selector and text")?;
            let id = node(doc, selector)?;
            doc.set_text_content(id, &args[1..].join(" "));
            doc.resolve();
            doc.request_redraw();
            ok
        }
        "set-attr" => {
            if args.len() < 2 {
                return Err("expected a selector, a name and a value".to_string());
            }
            let id = node(doc, &args[0])?;
            doc.set_attribute(id, &args[1], &args[2..].join(" "));
            doc.resolve();
            doc.request_redraw();
            ok
        }
        "settle" => {
            doc.settle();
            doc.request_redraw();
            ok
        }
        "png" => {
            let path = args.first().ok_or("expected a path")?;
            let image = doc.render_viewport();
            let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
            image
                .write_png(std::io::BufWriter::new(file))
                .map_err(|e| e.to_string())?;
            Ok(Some(format!("{} {}", image.width, image.height)))
        }
        _ => Ok(None),
    }
}

/// Durations in milliseconds, for the viewers' measurements.
#[derive(Default, Clone)]
pub struct Samples(pub Vec<f64>);

impl Samples {
    pub fn push(&mut self, ms: f64) {
        self.0.push(ms);
    }

    /// The value below which `p` percent of the samples fall.
    pub fn percentile(&self, p: f64) -> f64 {
        let mut sorted = self.0.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        if sorted.is_empty() {
            return 0.0;
        }
        let at = ((p / 100.0) * (sorted.len() - 1) as f64).round() as usize;
        sorted[at.min(sorted.len() - 1)]
    }

    /// `n=.. p50=.. p90=.. p99=.. max=..`, milliseconds.
    pub fn summary(&self) -> String {
        format!(
            "n={} p50={:.2} p90={:.2} p99={:.2} max={:.2}",
            self.0.len(),
            self.percentile(50.0),
            self.percentile(90.0),
            self.percentile(99.0),
            self.percentile(100.0)
        )
    }
}
