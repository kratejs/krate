//! The script engine against small pages written here: wrapper identity
//! and lifetime, the event path, tasks and jobs, modules, requests and
//! navigation. The differential tests against Chromium live in
//! `tools/scriptdiff`.

use krate_doc::control::Reply;
use krate_script::{Options, Page, Session};
use std::path::PathBuf;
use std::rc::Rc;

/// Writes a site into the test's own directory and returns its root.
fn site(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (path, text) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    root
}

pub fn open_page(name: &str, body: &str) -> Page {
    let html = format!("{DOC}{body}");
    open(&site(name, &[("index.html", &html)]), "index.html")
}

fn open(root: &PathBuf, page: &str) -> Page {
    let mut doc_options = krate_doc::Options::new(root, page);
    doc_options.viewport = (800, 600);
    let options = Options {
        virtual_time: Some(1_767_225_600_000.0),
        ..Options::default()
    };
    Page::open(
        doc_options,
        options,
        Rc::new(Session::new(None)),
        true,
        None,
    )
    .expect("page")
}

#[track_caller]
pub fn eval(page: &mut Page, source: &str) -> String {
    match page.exec(&format!("eval {source}")) {
        Reply::Ok(json) => json,
        Reply::Err(e) => panic!("{source}: {e}"),
        Reply::Unknown => panic!("eval is not a command"),
    }
}

#[track_caller]
pub fn ok(page: &mut Page, line: &str) -> String {
    match page.exec(line) {
        Reply::Ok(text) => text,
        Reply::Err(e) => panic!("{line}: {e}"),
        Reply::Unknown => panic!("{line}: unknown command"),
    }
}

const DOC: &str = "<!doctype html><html><head><title>t</title></head><body>";

#[test]
fn wrappers_are_stable_and_collected() {
    let root = site(
        "wrappers",
        &[("index.html", &format!("{DOC}<div id=a><p>one</p></div>"))],
    );
    let mut page = open(&root, "index.html");
    assert_eq!(eval(&mut page, "document.body === document.body"), "true");
    assert_eq!(
        eval(
            &mut page,
            "document.querySelector('p').parentNode === document.getElementById('a')"
        ),
        "true"
    );
    // An expando lives as long as its node is in the document, whoever
    // holds the wrapper.
    eval(&mut page, "document.querySelector('p').mark = 7, 0");
    ok(&mut page, "gc");
    assert_eq!(eval(&mut page, "document.querySelector('p').mark"), "7");
    // A detached tree is one unit: reaching a child keeps the root.
    eval(
        &mut page,
        "(() => { const d = document.createElement('div'); d.mark = 1; d.innerHTML = '<span><b></b></span>'; globalThis.kept = d.querySelector('b'); })()",
    );
    ok(&mut page, "gc");
    assert_eq!(eval(&mut page, "kept.parentNode.parentNode.mark"), "1");
    // Nothing reaches these: the nodes go with their wrappers.
    eval(
        &mut page,
        "(() => { for (let i = 0; i < 500; i++) { const d = document.createElement('div'); d.appendChild(document.createElement('span')); } delete globalThis.kept; })()",
    );
    ok(&mut page, "gc");
    let heap = ok(&mut page, "heap");
    assert!(heap.contains("\"detached_roots\":0"), "{heap}");
    // Removed from the document with no wrapper inside: freed at once.
    let before = page.doc.inner().tree().len();
    eval(
        &mut page,
        "document.getElementById('a').innerHTML = '<i>1</i><i>2</i><i>3</i>', 0",
    );
    eval(
        &mut page,
        "document.getElementById('a').textContent = '', 0",
    );
    ok(&mut page, "gc");
    assert!(page.doc.inner().tree().len() <= before, "nodes leaked");
}

#[test]
fn a_click_activates_before_its_listeners() {
    let root = site(
        "events",
        &[(
            "index.html",
            &format!(
                "{DOC}<form id=f><input id=c type=checkbox><input id=t value=a><button id=b>go</button></form>
<script>
var log = [];
var c = document.getElementById('c');
c.addEventListener('click', function (e) {{ log.push('click ' + c.checked); if (window.veto) e.preventDefault(); }});
c.addEventListener('input', function () {{ log.push('input ' + c.checked); }});
c.addEventListener('change', function () {{ log.push('change ' + c.checked); }});
document.addEventListener('click', function (e) {{ log.push('doc ' + e.eventPhase + ' ' + (e.target === c)); }}, true);
document.getElementById('f').addEventListener('submit', function (e) {{ log.push('submit ' + e.submitter.id); e.preventDefault(); }});
</script>"
            ),
        )],
    );
    let mut page = open(&root, "index.html");
    ok(&mut page, "click #c");
    assert_eq!(
        eval(&mut page, "log.splice(0).join('|')"),
        "\"doc 1 true|click true|input true|change true\""
    );
    // Prevented: the checkbox goes back and no input event follows.
    eval(&mut page, "window.veto = true, 0");
    ok(&mut page, "click #c");
    assert_eq!(
        eval(&mut page, "log.splice(0).join('|') + ' ' + c.checked"),
        "\"doc 1 true|click false true\""
    );
    // A script's click takes the same path.
    eval(&mut page, "window.veto = false; c.click(); 0");
    assert_eq!(
        eval(&mut page, "log.splice(0).join('|')"),
        "\"doc 1 true|click false|input false|change false\""
    );
    ok(&mut page, "click #b");
    assert_eq!(
        eval(
            &mut page,
            "log.filter((l) => l.startsWith('submit')).join()"
        ),
        "\"submit b\""
    );
    // Typing: input per key, change when the field loses the focus.
    eval(
        &mut page,
        "(() => { const t = document.getElementById('t'); log = []; t.addEventListener('input', (e) => log.push('i:' + t.value + ':' + e.inputType + ':' + e.data)); t.addEventListener('change', () => log.push('c:' + t.value)); })()",
    );
    ok(&mut page, "click #t");
    ok(&mut page, "type xy");
    ok(&mut page, "key Backspace");
    ok(&mut page, "click #c");
    assert_eq!(
        eval(&mut page, "log.filter((l) => l[1] === ':').join('|')"),
        "\"i:ax:insertText:x|i:axy:insertText:y|i:ax:deleteContentBackward:null|c:ax\""
    );
}

#[test]
fn host_listeners_see_script_events() {
    let root = site(
        "host",
        &[("index.html", &format!("{DOC}<button id=b>b</button>"))],
    );
    let mut page = open(&root, "index.html");
    let seen = Rc::new(std::cell::Cell::new(0));
    let button = page.doc.select("#b").unwrap();
    let count = seen.clone();
    page.doc.add_listener(button, "click", false, move |_, _| {
        count.set(count.get() + 1)
    });
    eval(&mut page, "document.getElementById('b').click(), 0");
    ok(&mut page, "click #b");
    assert_eq!(seen.get(), 2);
}

#[test]
fn jobs_run_before_the_next_task() {
    let root = site(
        "tasks",
        &[(
            "index.html",
            &format!(
                "{DOC}<script>
var log = [];
setTimeout(function () {{ log.push('t2'); }}, 20);
setTimeout(function () {{ log.push('t1'); Promise.resolve().then(function () {{ log.push('job'); }}); }}, 10);
setTimeout(function () {{ log.push('t1b'); }}, 10);
requestAnimationFrame(function (t) {{ log.push('frame'); }});
queueMicrotask(function () {{ log.push('micro'); }});
log.push('sync');
</script>"
            ),
        )],
    );
    let mut page = open(&root, "index.html");
    assert_eq!(eval(&mut page, "log.join()"), "\"sync,micro\"");
    ok(&mut page, "advance 30");
    assert_eq!(
        eval(&mut page, "log.join()"),
        "\"sync,micro,t1,job,t1b,frame,t2\""
    );
    assert_eq!(
        eval(
            &mut page,
            "new Promise((r) => setTimeout(() => r(Date.now() - 1767225600000), 5))"
        ),
        "35"
    );
}

#[test]
fn modules_and_import_maps() {
    let root = site(
        "modules",
        &[
            (
                "index.html",
                &format!(
                    "{DOC}<script type=importmap>{{\"imports\":{{\"lib\":\"/js/lib.js\"}}}}</script>
<script>var order = ['classic'];</script>
<script type=module src=/js/main.js></script>
<script defer src=/js/deferred.js></script>
<script>order.push('inline'); document.addEventListener('DOMContentLoaded', function () {{ order.push('ready'); }});</script>"
                ),
            ),
            ("js/lib.js", "export const name = 'lib'; export const url = import.meta.url;"),
            (
                "js/main.js",
                "import { name, url } from 'lib'; order.push('module ' + name + ' ' + url); import('./late.js').then((m) => order.push(m.default));",
            ),
            ("js/late.js", "export default 'late ' + new URL('.', import.meta.url).pathname;"),
            ("js/deferred.js", "order.push('deferred ' + document.currentScript.getAttribute('src'));"),
        ],
    );
    let mut page = open(&root, "index.html");
    ok(&mut page, "advance 10");
    // The dynamic import settles when its module is there; a browser has
    // to fetch it, here it is read at once.
    assert_eq!(
        eval(&mut page, "order.filter((o) => !o.startsWith('late')).join('|') + ' ' + document.readyState"),
        "\"classic|inline|module lib https://app.localhost/js/lib.js|deferred /js/deferred.js|ready complete\""
    );
    assert_eq!(
        eval(&mut page, "order.find((o) => o.startsWith('late'))"),
        "\"late /js/\""
    );
    assert_eq!(ok(&mut page, "console"), "[]");
}

#[test]
fn a_field_takes_a_selection_and_an_error_logs_its_message_once() {
    let root = site(
        "selection",
        &[("index.html", &format!("{DOC}<textarea id=t>abc</textarea>"))],
    );
    let mut page = open(&root, "index.html");
    // The id of a node is larger than 32 bits.
    eval(&mut page, "document.getElementById('t').setSelectionRange(1, 2)");
    eval(&mut page, "console.log(new Error('once'))");
    let console = ok(&mut page, "console");
    assert_eq!(console.matches("Error: once").count(), 1, "{console}");
}

#[test]
fn a_number_of_any_size_from_a_page_is_taken() {
    let root = site("numbers", &[("index.html", &format!("{DOC}<button id=b>b</button>"))]);
    let mut page = open(&root, "index.html");
    eval(&mut page, "history.go(5e9)");
    eval(&mut page, "history.go(-Infinity)");
    eval(
        &mut page,
        "document.getElementById('b').dispatchEvent(new MouseEvent('click', {bubbles: true, button: 5e9}))",
    );
    eval(
        &mut page,
        "document.getElementById('b').dispatchEvent(new MouseEvent('mouseup', {button: 1.5}))",
    );
}

#[test]
fn errors_reach_the_console() {
    // The event of an error says where it was thrown.
    let listen = "onerror = (m, file, line) => document.title = file.split('/').pop() + ':' + line;";
    let root = site(
        "errors",
        &[
            ("index.html", &format!("{DOC}<script src=/bad.js></script><script>Promise.reject(new Error('later'));</script>").replace("<script src=", &format!("<script>{listen}</script><script src="))),
            ("bad.js", "\nfunction f() {\n  missing();\n}\nf();\n"),
        ],
    );
    let mut page = open(&root, "index.html");
    ok(&mut page, "advance 1");
    let console = ok(&mut page, "console");
    assert_eq!(eval(&mut page, "document.title"), "\"bad.js:3\"");
    assert!(console.contains("Uncaught ReferenceError"), "{console}");
    assert!(
        console.contains("\"file\":\"https://app.localhost/bad.js\",\"line\":3"),
        "{console}"
    );
    assert!(
        console.contains("Uncaught (in promise) Error: later"),
        "{console}"
    );
}

#[test]
fn fetch_streams_and_fails() {
    let root = site(
        "fetch",
        &[
            ("index.html", &format!("{DOC}<p id=out></p>")),
            ("data.json", "{\"n\": 3}"),
            ("big.txt", &"abcdefghij".repeat(100)),
        ],
    );
    let mut page = open(&root, "index.html");
    assert_eq!(
        eval(
            &mut page,
            "fetch('/data.json').then((r) => r.json()).then((j) => j.n)"
        ),
        "3"
    );
    assert_eq!(
        eval(
            &mut page,
            "fetch('/big.txt').then(async (r) => { const reader = r.body.getReader(); let n = 0; for (;;) { const { value, done } = await reader.read(); if (done) break; n += value.length; } return [r.status, r.headers.get('content-type'), n]; })"
        ),
        "[200,\"text/plain; charset=utf-8\",1000]"
    );
    assert_eq!(
        eval(&mut page, "fetch('/none').then((r) => [r.status, r.ok])"),
        "[404,false]"
    );
    assert_eq!(
        eval(
            &mut page,
            "fetch('https://example.com/').then(() => 'ok', (e) => e.name + ': ' + e.message)"
        ),
        "\"TypeError: Failed to fetch\""
    );
    assert_eq!(
        eval(
            &mut page,
            "(() => { const c = new AbortController(); const p = fetch('/big.txt', { signal: c.signal }).then(() => 'ok', (e) => e.name); c.abort(); return p; })()"
        ),
        "\"AbortError\""
    );
}

#[test]
fn navigation_replaces_the_page() {
    let root = site(
        "nav",
        &[
            (
                "index.html",
                &format!("{DOC}<a id=l href=/two/>two</a><a id=h href=#frag>frag</a><div style=height:2000px></div><h2 id=frag>f</h2><script>var first = 1; sessionStorage.setItem('k', 'v');</script>"),
            ),
            ("two/index.html", &format!("{DOC}<p id=p>two</p><script>var second = 2;</script>")),
        ],
    );
    let mut page = open(&root, "index.html");
    // A fragment: the same document, a new history entry, scrolled.
    ok(&mut page, "click #h");
    ok(&mut page, "advance 10");
    assert_eq!(
        eval(
            &mut page,
            "[location.hash, history.length, scrollY > 1000, typeof first]"
        ),
        "[\"#frag\",2,true,\"number\"]"
    );
    // A link to another page: another document and another engine.
    eval(&mut page, "window.scrollTo(0, 0), 0");
    ok(&mut page, "click #l");
    ok(&mut page, "advance 10");
    assert_eq!(page.loads, 2);
    assert_eq!(
        eval(&mut page, "[location.pathname, typeof first, second, sessionStorage.getItem('k'), history.length]"),
        "[\"/two/\",\"undefined\",2,\"v\",3]"
    );
    // Back across documents loads the first again, at its entry.
    eval(&mut page, "history.back(), 0");
    ok(&mut page, "advance 10");
    assert_eq!(page.loads, 3);
    assert_eq!(
        eval(
            &mut page,
            "[location.pathname + location.hash, typeof second, first]"
        ),
        "[\"/#frag\",\"undefined\",1]"
    );
    // Back within the document: popstate, no load.
    eval(
        &mut page,
        "window.pops = 0; addEventListener('popstate', () => pops++); history.back(); 0",
    );
    ok(&mut page, "advance 10");
    assert_eq!(page.loads, 3);
    assert_eq!(eval(&mut page, "[location.hash, pops]"), "[\"\",1]");
}

#[test]
fn modal_dialog() {
    let root = site(
        "dialog",
        &[(
            "index.html",
            &format!("{DOC}<dialog id=d><button id=x>x</button></dialog>"),
        )],
    );
    let mut page = open(&root, "index.html");
    assert_eq!(
        eval(
            &mut page,
            "getComputedStyle(document.getElementById('d')).display"
        ),
        "\"none\""
    );
    eval(&mut page, "document.getElementById('d').showModal(), 0");
    assert_eq!(
        eval(&mut page, "(() => { const d = document.getElementById('d'); return [d.open, d.matches(':modal'), getComputedStyle(d).position, document.activeElement.id]; })()"),
        "[true,true,\"fixed\",\"x\"]"
    );
    eval(&mut page, "document.getElementById('d').close(), 0");
    assert_eq!(
        eval(&mut page, "document.getElementById('d').matches(':modal')"),
        "false"
    );
}

// Chromium's numbers for the same page in an 800 by 600 viewport: with
// `block: "center"` the box (with its scroll margin) is centred in the
// scrollport without its scroll padding, and a fixed header stays put.
#[test]
fn scroll_into_view_centres_in_the_padded_scrollport() {
    let page = format!(
        "{DOC}<style>html {{ scroll-padding-top: 80px }} body {{ margin: 0 }} \
         #bar {{ position: fixed; top: 0; left: 0; right: 0; height: 60px }} \
         #t {{ height: 40px; margin-top: 2000px; scroll-margin-top: 20px }} \
         #end {{ height: 2000px }}</style><div id=bar></div><div id=t></div><div id=end></div>"
    );
    let root = site("scroll-center", &[("index.html", &page)]);
    let mut p = open(&root, "index.html");
    assert_eq!(
        eval(
            &mut p,
            "document.getElementById('t').scrollIntoView({block: 'center'}); scrollY"
        ),
        "1670"
    );
    assert_eq!(
        eval(
            &mut p,
            "Math.round(document.getElementById('t').getBoundingClientRect().top)"
        ),
        "330"
    );
    assert_eq!(
        eval(
            &mut p,
            "document.getElementById('bar').getBoundingClientRect().top"
        ),
        "0"
    );
    assert_eq!(
        eval(&mut p, "document.elementFromPoint(400, 30).id"),
        "\"bar\""
    );
}

/// Path measuring as it was before the measured paths were kept: every
/// query walked the path data from the start.
const WALK_EACH_TIME: &str = r#"
const f32 = Math.fround;
const mid32 = (a, b) => [f32(f32(a[0] + b[0]) / 2), f32(f32(a[1] + b[1]) / 2)];
const line32 = (a, b) => {
  const dx = f32(b[0] - a[0]);
  const dy = f32(b[1] - a[1]);
  return f32(Math.sqrt(f32(f32(dx * dx) + f32(dy * dy))));
};
const dot32 = (p) => f32(f32(p[0] * p[0]) + f32(p[1] * p[1]));
// Walks path data. Without `desired` returns the total length; with it,
// the point at that length.
function traversePath(d, desired) {
  const wantPoint = desired !== undefined;
  let total = 0;
  let current = [0, 0];
  let previous = [0, 0];
  let start = [0, 0];
  let found = false;

  // The length of a quadratic (3 points) or cubic (4 points) curve.
  const curve = (c) => {
    const cubic = c.length === 4;
    const scale = cubic ? (dot32(c[0]) + dot32(c[1]) + dot32(c[2]) + dot32(c[3])) / 16 : (dot32(c[0]) + dot32(c[1]) + dot32(c[2])) / 9;
    if (scale < 1e-16) return 0;
    const stack = [];
    let length = 0;
    let cur = c;
    let depth = 0;
    for (;;) {
      const last = cur[cur.length - 1];
      const polygon = cubic ? f32(f32(line32(cur[0], cur[1]) + line32(cur[1], cur[2])) + line32(cur[2], cur[3])) : f32(line32(cur[0], cur[1]) + line32(cur[1], cur[2]));
      const gap = f32(polygon - line32(cur[0], last));
      if ((gap * gap) / scale > 1e-16 && depth < 20) {
        depth++;
        if (cubic) {
          const m = mid32(cur[1], cur[2]);
          const l1 = mid32(cur[0], cur[1]);
          const l2 = mid32(l1, m);
          const r2 = mid32(cur[2], cur[3]);
          const r1 = mid32(r2, m);
          const e = mid32(l2, r1);
          stack.push([[e, r1, r2, cur[3]], depth]);
          cur = [cur[0], l1, l2, e];
        } else {
          const l = mid32(cur[0], cur[1]);
          const r = mid32(cur[1], cur[2]);
          const e = mid32(l, r);
          stack.push([[e, r, cur[2]], depth]);
          cur = [cur[0], l, e];
        }
      } else {
        length = f32(length + polygon);
        if (wantPoint) {
          previous = cur[0];
          current = last;
          if (f32(total + length) > desired) break;
        }
        if (stack.length === 0) break;
        [cur, depth] = stack.pop();
      }
    }
    return length;
  };
  const segmentDone = () => {
    if (wantPoint && total >= desired) {
      const slope = f32(Math.atan2(f32(current[1] - previous[1]), f32(current[0] - previous[0])));
      const offset = f32(desired - total);
      current = [f32(current[0] + f32(offset * f32(Math.cos(slope)))), f32(current[1] + f32(offset * f32(Math.sin(slope))))];
      found = true;
    }
    previous = current;
  };
  const lineTo = (p) => {
    total = f32(total + line32(current, p));
    current = p;
    segmentDone();
  };
  const curveTo = (c) => {
    total = f32(total + curve(c));
    if (!wantPoint) current = c[c.length - 1];
    segmentDone();
  };

  const tokens = String(d).match(/[a-zA-Z]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g) || [];
  let i = 0;
  let cmd = '';
  let last = '';
  let control = [0, 0];
  // The pen as path data sees it: `current` stops moving once the point
  // is found inside a curve.
  let pen = [0, 0];
  const num = () => f32(parseFloat(tokens[i++]));
  while (i < tokens.length && !found) {
    if (/[a-zA-Z]/.test(tokens[i])) cmd = tokens[i++];
    else if (cmd === 'M') cmd = 'L';
    else if (cmd === 'm') cmd = 'l';
    else if (cmd === '' || cmd === 'Z' || cmd === 'z') break;
    const upper = cmd.toUpperCase();
    const rel = cmd !== upper;
    const at = () => {
      const x = num();
      const y = num();
      return rel ? [f32(pen[0] + x), f32(pen[1] + y)] : [x, y];
    };
    switch (upper) {
      case 'M':
        pen = at();
        current = pen;
        start = pen;
        segmentDone();
        break;
      case 'L':
        pen = at();
        lineTo(pen);
        break;
      case 'H': {
        const x = num();
        pen = [rel ? f32(pen[0] + x) : x, pen[1]];
        lineTo(pen);
        break;
      }
      case 'V': {
        const y = num();
        pen = [pen[0], rel ? f32(pen[1] + y) : y];
        lineTo(pen);
        break;
      }
      case 'C':
      case 'S': {
        const from = pen;
        const c1 = upper === 'C' ? at() : last === 'C' || last === 'S' ? [f32(2 * pen[0] - control[0]), f32(2 * pen[1] - control[1])] : pen;
        const c2 = at();
        const end = at();
        control = c2;
        pen = end;
        curveTo([from, c1, c2, end]);
        break;
      }
      case 'Q':
      case 'T': {
        const from = pen;
        const q = upper === 'Q' ? at() : last === 'Q' || last === 'T' ? [f32(2 * pen[0] - control[0]), f32(2 * pen[1] - control[1])] : pen;
        const end = at();
        control = q;
        pen = end;
        curveTo([from, q, end]);
        break;
      }
      case 'A': {
        // Arcs are measured along their chord.
        i += 5;
        pen = at();
        lineTo(pen);
        break;
      }
      case 'Z':
        pen = start;
        lineTo(pen);
        break;
      default:
        i = tokens.length;
    }
    last = upper;
  }
  return wantPoint ? current : total;
}
"#;

#[test]
fn path_lengths_and_points_are_those_of_a_walk_each_time() {
    let page = format!("{DOC}<svg><path id=p /></svg>");
    let root = site("path-measure", &[("index.html", &page)]);
    let mut p = open(&root, "index.html");
    let paths = [
        "M 5 6 L 5 40 C 5 52, 17 52, 17 64 L 17 90 C 17 100, 5 100, 5 110 L 5 300",
        "m10 10 h 30 v 20 h -30 z m 40 0 l 10 10",
        "M0 0 Q 50 100 100 0 T 200 0 S 250 50 300 0 A 10 10 0 0 1 320 20 Z",
        "M 1.5e1 .5 c 3 4 5 6 7 8 s 1 1 2 2 l -3 -3 L 0 0 0 0 1 1",
        "M 3 3 C 3 3 3 3 3 3 L 10 3",
        "M 0.00000001 0 C 0 0 0 0 0 0.00000001 L 0.5 0.3 C 0 0 0 0 0 0 L 0.00000002 0.00000003",
        "",
        "M 10 10",
    ];
    let source = format!(
        "(() => {{ {WALK_EACH_TIME}
        const el = document.getElementById('p');
        const bad = [];
        let seed = 12345;
        const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
        const num = () => (rnd() * 200 - 50).toFixed(rnd() < 0.5 ? 0 : 3);
        const generated = [];
        for (let k = 0; k < 10; k++) {{
          let d = 'M ' + num() + ' ' + num();
          for (let j = 0; j < 12; j++) {{
            const c = 'LlHhVvCcSsQqTtZ'[Math.floor(rnd() * 15)];
            const args = {{ L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, Z: 0 }}[c.toUpperCase()];
            d += ' ' + c;
            for (let a = 0; a < args; a++) d += ' ' + num();
          }}
          generated.push(d);
        }}
        for (const d of [...{paths:?}, ...generated]) {{
          el.setAttribute('d', d);
          const total = el.getTotalLength();
          if (!Object.is(total, traversePath(d))) bad.push([d, 'total', total, traversePath(d)]);
          const distances = [total, f32(total / 2), 0];
          for (let i = -2; i <= 26; i++) distances.push(Math.max(0, (total * i) / 24 + (i % 3) * 0.37));
          for (const at of distances) {{
            const want = traversePath(d, f32(at));
            const got = el.getPointAtLength(at);
            if (!Object.is(got.x, want[0]) || !Object.is(got.y, want[1])) bad.push([d, at, got.x, got.y, want]);
          }}
        }}
        return bad;
        }})()"
    );
    assert_eq!(eval(&mut p, &source), "[]");
}

/// FNV-1a (32 bits) of a text as UTF-16 code units: the name the build
/// gives an inline script (`scriptName` of the boot code).
fn inline_name(text: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    for u in text.encode_utf16() {
        h ^= u as u32;
        h = h.wrapping_mul(0x01000193);
    }
    format!("inline:{h:08x}")
}

#[test]
fn only_the_named_scripts_run() {
    let kept = "window.inlineKept = 1";
    let root = site(
        "only-named",
        &[
            (
                "index.html",
                &format!(
                    "{DOC}<script src=/a.js?v=2></script><script src=/b.js></script>\
                     <script>{kept}</script><script>window.inlineDropped = 1</script>\
                     <script src=/c.js defer></script>"
                ),
            ),
            ("a.js", "window.aRan = 1"),
            ("b.js", "window.bRan = 1"),
            ("c.js", "window.cRan = 1"),
        ],
    );
    let mut doc_options = krate_doc::Options::new(&root, "index.html");
    doc_options.viewport = (800, 600);
    let options = Options {
        virtual_time: Some(1_767_225_600_000.0),
        init_script: Some(format!(
            "globalThis.__krateOnlyScriptList = ['/a.js', '/c.js', '{}'];",
            inline_name(kept)
        )),
        ..Options::default()
    };
    let mut page = Page::open(
        doc_options,
        options,
        Rc::new(Session::new(None)),
        true,
        None,
    )
    .expect("page");
    assert_eq!(
        eval(
            &mut page,
            "[window.aRan, window.bRan, window.cRan, window.inlineKept, window.inlineDropped].map(String).join()"
        ),
        "\"1,undefined,1,1,undefined\""
    );
}

#[test]
fn links_resolve_without_a_search_for_base() {
    let root = site(
        "base",
        &[(
            "a/index.html",
            &format!("{DOC}<a id=l href=x/y?z>l</a><base target=_top><base id=b href=/deep/></body>"),
        )],
    );
    let mut page = open(&root, "a/index.html");
    eval(
        &mut page,
        "Document.prototype.querySelector = () => { throw new Error('searched') }, 0",
    );
    let read = "[document.getElementById('l').pathname, new URL(document.baseURI).pathname].join()";
    assert_eq!(eval(&mut page, read), "\"/deep/x/y,/deep/\"");
    eval(&mut page, "document.getElementById('b').remove()");
    assert_eq!(eval(&mut page, read), "\"/a/x/y,/a/\"");
}

#[test]
fn class_lists_follow_the_attribute() {
    let root = site("tokens", &[("index.html", &format!("{DOC}<p id=p class='a  b a'></p></body>"))]);
    let mut page = open(&root, "index.html");
    let run = "(() => { const p = document.getElementById('p'), l = p.classList, out = [];
        out.push([...l].join('|'), l.length, l.toggle('b', true), l.toggle('c', false), p.className);
        p.className = 'x y'; out.push(l.contains('a'), l[1]);
        const seen = [...l]; l.add('z'); seen.push('own'); out.push(l.value, l.toggle('x'), l.toggle('w'));
        p.removeAttribute('class'); out.push(l.length, l.item(0));
        for (const bad of ['', 'a b']) try { l.toggle(bad) } catch (e) { out.push(e.name) }
        return out.join() })()";
    assert_eq!(
        eval(&mut page, &run.replace('\n', " ")),
        "\"a|b,2,true,false,a  b a,false,y,x y z,false,true,0,,SyntaxError,InvalidCharacterError\""
    );
}

/// A site whose build compiled its scripts, from other sources than it serves.
struct Compiled(Vec<(&'static str, &'static str, Vec<u8>)>);

impl krate_doc::Source for Compiled {
    fn read(&self, url: &str) -> Option<Vec<u8>> {
        let path = url.strip_prefix(krate_doc::ORIGIN)?;
        let found = self.0.iter().find(|(p, ..)| *p == path)?;
        Some(found.1.as_bytes().to_vec())
    }

    fn compiled(&self, url: &str, source: &[u8], engine: &str) -> Option<Vec<u8>> {
        assert!(!engine.is_empty());
        let path = url.strip_prefix(krate_doc::ORIGIN)?;
        let found = self.0.iter().find(|(p, ..)| *p == path)?;
        assert_eq!(found.1.as_bytes(), source);
        Some(found.2.clone()).filter(|c| !c.is_empty())
    }
}

/// The modules that one imports are declared with it, and need no exports then.
struct Nothing;

impl rquickjs::loader::Resolver for Nothing {
    fn resolve<'js>(
        &mut self,
        _: &rquickjs::Ctx<'js>,
        _: &str,
        name: &str,
        _: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        Ok(name.to_string())
    }
}

impl rquickjs::loader::Loader for Nothing {
    fn load<'js>(
        &mut self,
        ctx: &rquickjs::Ctx<'js>,
        name: &str,
        _: Option<rquickjs::loader::ImportAttributes<'js>>,
    ) -> rquickjs::Result<rquickjs::Module<'js, rquickjs::module::Declared>> {
        rquickjs::Module::declare(ctx.clone(), name, "")
    }
}

#[test]
fn modules_that_were_compiled_ahead() {
    let compile = |path: &str, source: &str| {
        let runtime = rquickjs::Runtime::new().unwrap();
        runtime.set_loader(Nothing, Nothing);
        let context = rquickjs::Context::full(&runtime).unwrap();
        context.with(|ctx| {
            let name = format!("{}{path}", krate_doc::ORIGIN);
            let module = rquickjs::Module::declare(ctx, name, source).unwrap();
            module.write(Default::default()).unwrap()
        })
    };
    let main = "import { b } from './b.js'; import { c } from './c.js'; window.got = [b, c, 'source'].join();";
    let site = Compiled(vec![
        (
            "/js/a.js",
            main,
            compile("/js/a.js", &main.replace("'source'", "'compiled ' + import.meta.url")),
        ),
        ("/js/b.js", "export const b = 'b';", compile("/js/b.js", "export const b = 'compiled b';")),
        // Nothing that the engine can read: the source runs.
        ("/js/c.js", "export const c = 'c';", b"damaged".to_vec()),
    ]);
    let mut options = krate_doc::Options::new("", "index.html");
    options.source = Some(std::sync::Arc::new(site));
    let html = format!("{DOC}<script type=module src=/js/a.js></script>");
    let mut doc = krate_doc::Doc::load(&html, &options);
    let mut embed = krate_script::Embed::new(true, None);
    embed.loaded(&mut doc, None);
    embed.tick(&mut doc);
    let value = embed.start(&mut doc, "window.got").unwrap();
    assert_eq!(
        embed.value(&mut doc, &value),
        Some(Ok("\"compiled b,c,compiled https://app.localhost/js/a.js\"".into()))
    );
    drop(value);
}

#[test]
fn children_by_number_do_not_wrap_the_others() {
    let items = "<li>x</li> ".repeat(500);
    let root = site("kids", &[("index.html", &format!("{DOC}<ul id=u>{items}</ul></body>"))]);
    let mut page = open(&root, "index.html");
    let js = "(() => { const u = document.getElementById('u'), a = u.childNodes, b = u.children;
        return [a.length, b.length, u.childElementCount, a[2].localName, a[3].nodeType, b[2] === a[4], b.item(499) === a[998],
          a[1000], b[500], a.item(-1), a.item(1e9), b.item(-1)].join() })()";
    assert_eq!(
        eval(&mut page, &js.replace('\n', " ")),
        "\"1000,500,500,li,3,true,true,,,,,\""
    );
    let heap = ok(&mut page, "heap");
    let wrappers = heap.split("\"wrappers\":").nth(1).expect("wrappers");
    let wrappers: u32 = wrappers[..wrappers.find(',').unwrap()].parse().unwrap();
    assert!(wrappers < 30, "{heap}");
    // They stay live.
    let live = "(() => { const u = document.getElementById('u'), a = u.childNodes; a[0].remove(); return [a.length, a[0].nodeType].join() })()";
    assert_eq!(eval(&mut page, live), "\"999,3\"");
}

#[test]
fn text_and_bytes() {
    let root = site("utf8", &[("index.html", &format!("{DOC}</body>"))]);
    let mut page = open(&root, "index.html");
    let js = "(() => { const e = new TextEncoder(), d = new TextDecoder(), out = [];
        const t = 'a\\u0000\\u00e9\\u20ac\\u{1f600}', b = e.encode(t);
        out.push([...b].join(' '), d.decode(b) === t, d.decode(b.subarray(1, 4).buffer) === t, d.decode(b.subarray(2, 4)));
        out.push([...e.encode('x\\ud800')].join(' '), d.decode(new Uint8Array([97, 255, 98, 0xe2, 0x82])));
        out.push(d.decode(new Uint8Array([0xef, 0xbb, 0xbf, 97])).length, new TextDecoder('utf-8', { ignoreBOM: true }).decode(new Uint8Array([0xef, 0xbb, 0xbf, 97])).length);
        let s = ''; for (const x of b) s += d.decode(new Uint8Array([x]), { stream: true }); out.push(s + d.decode() === t);
        for (const x of [[0xe2, 0x82], [255]]) try { out.push(new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(x))) } catch (x) { out.push(x.name) }
        out.push(d.decode(new Uint8Array(0)) === '', e.encode('').length);
        return out.join('|') })()";
    assert_eq!(
        eval(&mut page, &js.replace('\n', " ")),
        "\"97 0 195 169 226 130 172 240 159 152 128|true|true|\u{e9}|120 239 191 189|a\u{fffd}b\u{fffd}|1|2|true|TypeError|TypeError|true|0\""
    );
}

/// Keeps what the page wants saved.
#[derive(Default)]
struct Saves(std::cell::RefCell<Vec<(String, String, Option<Vec<u8>>)>>);

impl krate_script::Host for Saves {
    fn fetch(&self, _: krate_script::FetchRequest, sink: krate_script::FetchSink) {
        sink.error("nothing answers");
    }

    fn download(&self, url: &str, name: &str, body: Option<Vec<u8>>) {
        let saved = (url.to_owned(), name.to_owned(), body);
        self.0.borrow_mut().push(saved);
    }
}

#[test]
fn a_link_with_download_saves_and_blob_urls_answer() {
    let root = site("downloads", &[("index.html", DOC)]);
    let mut doc_options = krate_doc::Options::new(&root, "index.html");
    doc_options.viewport = (800, 600);
    let saves = Rc::new(Saves::default());
    let mut page = Page::open(
        doc_options,
        Options::default(),
        Rc::new(Session::new(None)),
        true,
        Some(Box::new({
            let saves = saves.clone();
            move |_| saves.clone() as Rc<dyn krate_script::Host>
        })),
    )
    .expect("page");
    // The URL is given up right after the click, as pages do.
    eval(
        &mut page,
        "(() => { const a = document.createElement('a'); const url = URL.createObjectURL(new Blob(['made here'], { type: 'text/plain' })); a.href = url; a.download = 'a.txt'; a.click(); globalThis.kept = URL.createObjectURL(new Blob(['still here'])); URL.revokeObjectURL(url); globalThis.gone = url; a.href = 'data:text/plain,in%20the%20link'; a.click(); a.href = '/file.bin'; a.download = ''; a.click(); })()",
    );
    eval(
        &mut page,
        "fetch(kept).then(r => r.text()).then(t => globalThis.read = t), fetch(gone).then(() => globalThis.old = 'there', () => globalThis.old = 'gone'), 0",
    );
    ok(&mut page, "idle 2000");
    assert_eq!(eval(&mut page, "[read, old]"), r#"["still here","gone"]"#);
    let saved = saves.0.borrow();
    let got: Vec<_> = saved
        .iter()
        .map(|(_, name, body)| (name.as_str(), body.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            ("a.txt", Some(&b"made here"[..])),
            ("a.txt", Some(&b"in the link"[..])),
            ("", None),
        ]
    );
    assert!(saved[2].0.ends_with("/file.bin"), "{}", saved[2].0);
}

#[test]
fn what_an_attribute_hides_from_above_has_no_box() {
    let root = site(
        "hidden-above",
        &[(
            "index.html",
            &format!("{DOC}<style>#bar[data-fit='3'] .pills {{ display: none }}</style><div id=bar data-fit=0><div class=pills><button id=b>one</button></div></div>"),
        )],
    );
    let mut page = open(&root, "index.html");
    let seen = "(() => { const b = document.getElementById('b'); return [b.offsetParent === null, b.offsetWidth > 0, b.getBoundingClientRect().width > 0, b.getClientRects().length]; })()";
    assert_eq!(eval(&mut page, seen), "[false,true,true,1]");
    eval(&mut page, "document.getElementById('bar').dataset.fit = '3', 0");
    assert_eq!(eval(&mut page, seen), "[true,false,false,0]");
    eval(&mut page, "document.getElementById('bar').dataset.fit = '0', 0");
    assert_eq!(eval(&mut page, seen), "[false,true,true,1]");
}

/// `document.fonts` lists the faces the sheets declare.
#[test]
fn font_faces_can_be_iterated() {
    let root = site(
        "fontfaces",
        &[(
            "index.html",
            "<!doctype html><style>@font-face{font-family:\"A B\";src:url(a.woff2);font-weight:700}\
             @media screen{@font-face{font-family:C;src:url(c.woff2);font-style:italic}}</style><body></body>",
        )],
    );
    let mut page = open(&root, "index.html");
    assert_eq!(
        eval(
            &mut page,
            "[...document.fonts].map((f) => [f.family, f.weight, f.style, f.status].join(',')).join(';')"
        ),
        "\"A B,700,normal,loaded;C,normal,italic,loaded\""
    );
    assert_eq!(
        eval(
            &mut page,
            "(() => { let n = 0; document.fonts.forEach(() => n++); return n + document.fonts.size })()"
        ),
        "4"
    );
}

#[test]
fn popover_says_its_state() {
    let root = site(
        "popover_state",
        &[(
            "index.html",
            &format!("{DOC}<div popover></div><div popover=manual></div><div popover=no></div><div></div>"),
        )],
    );
    let mut page = open(&root, "index.html");
    assert_eq!(
        eval(
            &mut page,
            "[...document.querySelectorAll('div')].map((d) => d.popover)"
        ),
        r#"["auto","manual","manual",null]"#
    );
}

const WATCHED: &str = r#"<style>body{margin:0} i{display:block;height:100px} #box{height:150px;overflow:auto;border:5px solid}</style>
<div id=box><i id=a></i><i id=b></i><i id=c></i></div><i id=d></i><div id=far style="height:3000px"></div><i id=e></i>
<script>
const seen = globalThis.seen = [], el = (id) => document.getElementById(id);
const io = globalThis.io = new IntersectionObserver((list) => {
  for (const r of list) seen.push([r.target.id, r.isIntersecting, Math.round(r.intersectionRatio * 100)]);
}, { threshold: [0, 0.5], rootMargin: '0px 0px -400px 0px' });
for (const id of 'abcde') io.observe(el(id));
const sizes = globalThis.sizes = [];
const ro = globalThis.ro = new ResizeObserver((list) => {
  for (const r of list) sizes.push([r.target.id, r.contentRect.height, r.borderBoxSize[0].blockSize]);
});
ro.observe(el('box'), { box: 'border-box' });
ro.observe(el('d'));
</script>"#;

/// The window is 600 pixels high, of which the observer looks at the upper 200.
#[test]
fn observers_hear_of_what_changed_and_of_nothing_else() {
    let root = site("observers", &[("index.html", &format!("{DOC}{WATCHED}"))]);
    let mut page = open(&root, "index.html");
    let mut said = |js: &str| {
        eval(&mut page, &format!("({js}, 0)"));
        ok(&mut page, "advance 50");
        eval(&mut page, "[seen.splice(0), sizes.splice(0)]")
    };
    assert_eq!(
        said("0"),
        r#"[[["a",true,100],["b",true,50],["c",false,0],["d",true,40],["e",false,0]],[["box",150,160],["d",100,100]]]"#
    );
    assert_eq!(said("0"), "[[],[]]");
    // Inside the box, whose edges cut them. A target that stays between the same
    // two thresholds is not told about.
    assert_eq!(
        said("el('box').scrollTop = 60"),
        r#"[[["a",true,40],["c",true,10]],[]]"#
    );
    assert_eq!(said("el('box').scrollTop = 61"), "[[],[]]");
    assert_eq!(
        said("scrollTo(0, 100)"),
        r#"[[["a",false,0],["b",true,44],["d",true,100]],[]]"#
    );
    // Hidden with the box around them; the one below comes to touch the edge.
    assert_eq!(
        said("el('box').style.display = 'none'"),
        r#"[[["b",false,0],["c",false,0],["d",true,0]],[["box",0,0]]]"#
    );
    said("(el('box').style.display = '', scrollTo(0, 0), el('box').scrollTop = 0)");
    // One that is not observed any more says nothing, one that is new does.
    assert_eq!(
        said(
            "(io.unobserve(el('a')), ro.unobserve(el('d')), el('d').style.height = '50px', el('a').remove(), io.observe(el('far')))"
        ),
        r#"[[["c",true,50],["d",true,80],["far",false,0]],[]]"#
    );
}

/// What is in a hidden box keeps the layout it had, and has no size all the same.
#[test]
fn a_size_in_a_hidden_box_is_none() {
    let body = "<div id=out><p id=in style='height:20px'>text</p></div>
        <script>const sizes = globalThis.sizes = [];
        new ResizeObserver((list) => sizes.push(list[0].contentRect.height)).observe(document.getElementById('in'));</script>";
    let root = site("hidden-size", &[("index.html", &format!("{DOC}{body}"))]);
    let mut page = open(&root, "index.html");
    let mut said = |display: &str| {
        let js = format!("(document.getElementById('out').style.display = '{display}', 0)");
        eval(&mut page, &js);
        ok(&mut page, "advance 50");
        eval(&mut page, "sizes.splice(0)")
    };
    assert_eq!(said(""), "[20]");
    assert_eq!(said("none"), "[0]");
    assert_eq!(said("none"), "[]");
    assert_eq!(said("contents"), "[20]");
}

/// One that was out of view when it left changes nothing for its observer, which
/// kept it, and with it all of the page it was in.
#[test]
fn observers_let_go_of_what_left_unseen() {
    let body = "<div style='height:5000px'></div><section></section>
        <script>globalThis.put = () => {
          const s = document.querySelector('section');
          s.innerHTML = '<div><p>text</p></div>';
          const e = s.querySelector('p');
          new IntersectionObserver(() => {}).observe(e);
          new ResizeObserver(() => {}).observe(e);
        };</script>";
    let root = site("unseen", &[("index.html", &format!("{DOC}{body}"))]);
    let mut page = open(&root, "index.html");
    for _ in 0..5 {
        eval(&mut page, "(put(), 0)");
        ok(&mut page, "advance 50");
        eval(&mut page, "(document.querySelector('section').textContent = '', 0)");
        ok(&mut page, "advance 50");
    }
    ok(&mut page, "gc");
    let heap = ok(&mut page, "heap");
    assert!(heap.contains("\"detached_roots\":0"), "{heap}");
}

/// Every target used to be asked about in several calls with each frame.
#[test]
fn a_frame_asks_about_all_targets_at_once() {
    let body = "<i style='display:block;height:40px'></i>".repeat(300);
    let script =
        "<script>const io = new IntersectionObserver(() => {}), ro = new ResizeObserver(() => {});
        for (const e of document.querySelectorAll('i')) { io.observe(e); ro.observe(e); }</script>";
    let root = site("many", &[("index.html", &format!("{DOC}{body}{script}"))]);
    let mut page = open(&root, "index.html");
    ok(&mut page, "advance 50");
    krate_doc::profile::take();
    eval(&mut page, "scrollTo(0, 3), 0");
    ok(&mut page, "advance 50");
    let (_, counts) = krate_doc::profile::take();
    assert!(counts.flushes < 60, "{counts:?}");
}

#[test]
fn a_captured_pointer_keeps_its_events_until_released() {
    let script = "const a = document.getElementById('a'); let seen = [];
        a.onpointerdown = (e) => a.setPointerCapture(e.pointerId);
        a.onpointermove = (e) => seen.push(e.clientX + ':' + a.hasPointerCapture(e.pointerId));";
    let root = site(
        "capture",
        &[(
            "index.html",
            &format!("{DOC}<div id=a style='position:absolute;left:0;top:0;width:50px;height:50px'></div><script>{script}</script>"),
        )],
    );
    let mut page = open(&root, "index.html");
    for line in ["mouse down 10 10 0 0", "mouse move 200 10 0 0", "mouse up 200 10 0 0", "mouse move 300 10 0 0"] {
        ok(&mut page, line);
    }
    assert_eq!(eval(&mut page, "seen.join()"), "\"200:true\"");
}

#[test]
fn submitting_an_invalid_form_focuses_the_first_control_that_takes_it() {
    let script = "document.getElementById('a').oninvalid = (e) => e.preventDefault();";
    let root = site(
        "invalid",
        &[(
            "index.html",
            &format!("{DOC}<form><input id=a required><input id=b required><input id=c required><button id=go>go</button></form><script>{script}</script>"),
        )],
    );
    let mut page = open(&root, "index.html");
    ok(&mut page, "click #go");
    assert_eq!(eval(&mut page, "document.activeElement.id"), "\"b\"");
}

#[test]
fn change_is_said_for_what_the_user_typed() {
    let script = "const by = (id) => document.getElementById(id); window.said = [];
        const fill = (button, field, value) => by(button).onclick = () => { by(field).focus(); if (value !== undefined) by(field).value = value; };
        fill('fill', 'filled', 'a'); fill('into', 'typed'); fill('prefill', 'prefilled', 'zz');
        by('masked').oninput = (e) => (e.target.value = 'M' + e.target.value.replace(/M/g, ''));
        by('again').oninput = (e) => (e.target.value = String(e.target.value));
        for (const i of document.querySelectorAll('input')) i.onchange = () => said.push(i.id + ' ' + i.value);";
    let html = "<button id=away>away</button><button id=fill>fill</button><button id=into>into</button><button id=prefill>prefill</button>
        <input id=filled><input id=typed><input id=masked><input id=again><input id=undone><input id=prefilled>";
    let root = site("changes", &[("index.html", &format!("{DOC}{html}<script>{script}</script>"))]);
    let mut page = open(&root, "index.html");
    let steps = [
        "click #fill", "click #away", "click #into", "key x", "click #away",
        "click #masked", "key a", "click #away", "click #again", "key a", "click #away",
        "click #undone", "key a", "key Backspace", "click #away",
        "click #prefill", "key a", "key Backspace", "click #away",
    ];
    for step in steps {
        ok(&mut page, step);
    }
    assert_eq!(eval(&mut page, "said.join(';')"), "\"typed x;masked Ma;again a\"");
}

#[test]
fn svg_text_measures_in_local_units_before_ancestor_transforms() {
    let mut page = open_page(
        "svg-text-local",
        "<svg width='480' height='160' viewBox='0 0 240 80'>\
         <g transform='translate(7 3) scale(1.1)'>\
         <text id='label' x='100' y='25' text-anchor='middle'>Release 17</text>\
         </g></svg>",
    );
    let check = r#"(() => {
      const label = document.getElementById('label');
      const box = label.getBBox(), len = label.getComputedTextLength();
      const view = label.getBoundingClientRect();
      const near = (a,b) => Math.abs(a-b) < 0.01;
      label.setAttribute('x','140');
      const moved = label.getBBox();
      label.setAttribute('transform','rotate(25)');
      const unchanged = label.getComputedTextLength();
      label.remove();
      return [label instanceof SVGTextElement, label instanceof SVGTextContentElement,
              len > 0, near(box.width, len), near(box.x + len/2, 100),
              box.y > 0, box.y < 25, near(view.width, len * 2.2),
              near(moved.x-box.x, 40), near(unchanged,len), label.getComputedTextLength()];
    })()"#;
    assert_eq!(eval(&mut page, check), "[true,true,true,true,true,true,true,true,true,true,0]");
}

#[test]
fn positioned_spans_contribute_their_advances_without_the_gap() {
    let mut page = open_page(
        "svg-chunk-advance",
        "<style>text { font-family: Arial; font-size: 16px; }</style>\
         <svg width='320' height='80'>\
         <text id='single' x='5' y='20'>ABC</text>\
         <text id='split' x='5' y='40'>ABC<tspan x='130'>ABC</tspan></text>\
         <text id='explicit' x='5' y='60' style='font:16px Arial'>ABC</text>\
         </svg>",
    );
    let check = r#"(() => {
      const len = id => document.getElementById(id).getComputedTextLength();
      const gap = document.getElementById('split').getBBox().width;
      return [len('single') > 0, Math.abs(len('split') - 2*len('single')) < .05,
              gap > len('split'), len('single') === len('explicit')];
    })()"#;
    assert_eq!(eval(&mut page, check), "[true,true,true,true]");
}
