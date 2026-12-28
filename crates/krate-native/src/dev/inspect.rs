//! The inspector of `krate native dev --inspector`: commands typed in the
//! terminal, each a script that the running page answers with text. Nothing of
//! it is part of a shell or of a built app.

use std::time::Duration;

use super::shell::Shell;

/// The shell gives up on a page after 45 seconds.
const PATIENCE: Duration = Duration::from_secs(50);

pub const HELP: &str =
    "inspector commands (console messages and errors of the pages are printed as they happen):
  tree [selector]    the elements with their boxes, from the body or from a selector
  inspect <selector> the box, attributes and computed styles of the first match
  eval <expression>  the value of an expression in the page
  views              the open views
  view <id>          ask that view from now on (view alone: the first one)
  help";

/// Elements of a tree that are printed at most.
const MOST: usize = 300;

const STYLES: [&str; 24] = [
    "display",
    "position",
    "box-sizing",
    "width",
    "height",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-weight",
    "line-height",
    "flex-direction",
    "z-index",
    "overflow-x",
    "opacity",
    "visibility",
];

/// `tag#id.class` and the box of an element, as functions of the page.
const NAMES: &str = "const name = e => e.localName + (e.id ? '#' + e.id : '') + [...e.classList].map(c => '.' + c).join('');
const box = e => { const r = e.getBoundingClientRect(), n = v => Math.round(v * 10) / 10; return `${n(r.x)},${n(r.y)} ${n(r.width)}x${n(r.height)}`; };
const find = s => { const e = document.querySelector(s); if (!e) throw new Error('no element matches ' + s); return e; };";

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn tree(selector: &str) -> String {
    let root = if selector.is_empty() {
        "document.body".to_owned()
    } else {
        format!("find({})", quoted(selector))
    };
    format!(
        "(() => {{ {NAMES}
const out = []; let left = 0;
const walk = (e, depth) => {{
  if (['script', 'style', 'template'].includes(e.localName)) return;
  if (out.length >= {MOST}) {{ left++; return; }}
  const own = [...e.childNodes].filter(c => c.nodeType === 3).map(c => c.data).join(' ').replace(/\\s+/g, ' ').trim();
  const text = own.length > 40 ? own.slice(0, 40) + '...' : own;
  out.push('  '.repeat(depth) + name(e) + '  [' + box(e) + ']' + (text ? '  \"' + text + '\"' : ''));
  for (const c of e.children) walk(c, depth + 1);
}};
walk({root}, 0);
if (left) out.push(`... and ${{left}} more; name a selector to see them`);
return out.join('\\n'); }})()"
    )
}

fn inspect(selector: &str) -> String {
    let styles = serde_json::to_string(&STYLES).unwrap_or_default();
    format!(
        "(() => {{ {NAMES}
const e = find({selector});
const s = getComputedStyle(e);
const path = []; for (let p = e; p && p.localName; p = p.parentElement) path.unshift(name(p));
const out = [path.join(' > '), 'box ' + box(e)];
for (const a of e.attributes) out.push('  ' + a.name + '=' + JSON.stringify(a.value));
out.push('computed');
for (const p of {styles}) out.push('  ' + p + ': ' + s.getPropertyValue(p));
return out.join('\\n'); }})()",
        selector = quoted(selector)
    )
}

fn eval(expression: &str) -> String {
    let expression = quoted(expression);
    format!(
        "(async () => {{ const v = await (0, eval)({expression});
if (v === undefined) return 'undefined';
if (v instanceof Element) return v.outerHTML.slice(0, 2000);
if (typeof v === 'function' || typeof v === 'symbol' || typeof v === 'bigint') return String(v);
try {{ return JSON.stringify(v, null, 2) ?? String(v); }} catch {{ return String(v); }} }})()"
    )
}

/// The state of one inspector.
#[derive(Debug, Default)]
pub struct Inspector {
    /// The view that is asked; empty is the first.
    view: String,
}

/// What a typed line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Ask {
    /// Nothing to send.
    Say(String),
    /// A command of the control channel, whose answer is the JSON of a text.
    Text(String),
    /// One whose answer is printed as it is.
    Raw(String),
}

impl Inspector {
    fn query(&self, script: &str) -> Ask {
        let script = format!("@json {}", quoted(script));
        Ask::Text(if self.view.is_empty() {
            format!("query {script}")
        } else {
            format!("query-in {} {script}", self.view)
        })
    }

    pub fn read(&mut self, line: &str) -> Ask {
        let line = line.trim();
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match command {
            "" => Ask::Say(String::new()),
            "help" => Ask::Say(HELP.into()),
            "tree" => self.query(&tree(rest)),
            "inspect" | "i" if !rest.is_empty() => self.query(&inspect(rest)),
            "eval" if !rest.is_empty() => self.query(&eval(rest)),
            "views" => Ask::Raw("views".into()),
            "view" => {
                self.view = rest.split_whitespace().next().unwrap_or_default().into();
                let which = if self.view.is_empty() {
                    "the first view".into()
                } else {
                    format!("view {}", self.view)
                };
                Ask::Say(format!("asking {which}"))
            }
            _ => Ask::Say(format!("unknown command {line:?}; type help")),
        }
    }

    /// Does what a line asks and gives what to print.
    pub fn run(&mut self, line: &str, shell: &Shell) -> String {
        let (command, text) = match self.read(line) {
            Ask::Say(said) => return said,
            Ask::Text(command) => (command, true),
            Ask::Raw(command) => (command, false),
        };
        match shell.send(&command, PATIENCE) {
            Ok(value) if text => serde_json::from_str(&value).unwrap_or(value),
            Ok(value) => value,
            // The stack of an error came on one line.
            Err(why) => format!("error: {}", why.replace(" |     at ", "\n    at ")),
        }
    }
}
