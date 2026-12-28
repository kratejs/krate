//! Regression tests for W4C static lowering fixes (UI Pro templates).

use krate_ir::html::{RenderOptions, render_page};
use krate_ir::{IrContext, ModuleSet, SourceLoader, TierConfig, compile_page_in};
use oxc_allocator::Allocator;
use std::collections::HashMap;

struct MemLoader(HashMap<String, String>);

impl SourceLoader for MemLoader {
    fn resolve(&self, importer: &str, spec: &str) -> Option<String> {
        let dir = importer.rsplit_once('/').map_or("", |(d, _)| d);
        let raw = if let Some(rest) = spec.strip_prefix("./") {
            if dir.is_empty() {
                rest.to_owned()
            } else {
                format!("{dir}/{rest}")
            }
        } else if let Some(rest) = spec.strip_prefix("../") {
            let parent = dir.rsplit_once('/').map_or("", |(d, _)| d);
            if parent.is_empty() {
                rest.to_owned()
            } else {
                format!("{parent}/{rest}")
            }
        } else {
            spec.to_owned()
        };
        for cand in [
            raw.clone(),
            format!("{raw}.tsx"),
            format!("{raw}.ts"),
            format!("{raw}/index.ts"),
            format!("{raw}/index.tsx"),
        ] {
            if self.0.contains_key(&cand) {
                return Some(cand);
            }
        }
        None
    }

    fn load(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

fn render(files: &[(&str, &str)], entry: &str) -> (String, usize, usize) {
    let map: HashMap<String, String> = files
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let loader = MemLoader(map);
    let alloc = Allocator::default();
    let tiers = TierConfig::default();
    let mut set = ModuleSet::new();
    let src = loader.load(entry).expect("entry exists");
    let entry_id = set.add_entry(&alloc, entry, &src, &tiers).expect("parse");
    set.load_imports(&alloc, &tiers, &loader);
    let ctx = IrContext::default();
    let ir = compile_page_in(&ctx, &alloc, &set, entry_id, &[]).expect("compile");
    let html = render_page(&ir, RenderOptions::default());
    let declined = ir.declined.len();
    let unsupported = ir.unsupported.len();
    (html, declined, unsupported)
}

#[test]
fn w4c_large_star_barrel_resolves_components_statically() {
    let mut owned: Vec<(String, String)> = Vec::new();
    let mut barrel = String::new();
    for i in 0..270 {
        let name = format!("blocks/b{i}.tsx");
        let src = format!("export function Block{i}() {{ return <section>block-{i}</section>; }}");
        owned.push((name, src));
        barrel.push_str(&format!("export * from './b{i}';\n"));
    }
    owned.push(("blocks/index.ts".to_owned(), barrel));
    owned.push((
        "pages/index.tsx".to_owned(),
        r#"import { Block0, Block269 } from '../blocks';
export default function Page() { return <main><Block0 /><Block269 /></main>; }"#
            .to_owned(),
    ));
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (html, declined, unsupported) = render(&refs, "pages/index.tsx");
    assert_eq!(declined, 0);
    assert_eq!(unsupported, 0);
    assert_eq!(
        html,
        "<main><section>block-0</section><section>block-269</section></main>"
    );
}

#[test]
fn w4c_var_and_exported_literal_constants_evaluate_statically() {
    let (html, declined, unsupported) = render(
        &[
            (
                "themes/index.ts",
                r#"
export const themes = [
  { id: "ember", fonts: ["Figtree:wght@400..700", "JetBrains+Mono:wght@400..600"] },
  { id: "signal", fonts: ["Mona+Sans:wght@400..900", "JetBrains+Mono:wght@400..600"] },
];
export function googleFontsHref() {
  var seen = {};
  var out = [];
  for (var i = 0; i < themes.length; i++) {
    for (var j = 0; j < themes[i].fonts.length; j++) {
      var f = themes[i].fonts[j];
      var k = f.split(":")[0];
      if (seen[k]) continue;
      seen[k] = true;
      out.push("family=" + f);
    }
  }
  return "https://fonts.example/" + out.join("&");
}
"#,
            ),
            (
                "ui/avatar.tsx",
                r#"
var STATUS_TEXT = { online: "Online", away: "Away" };
export function Avatar(props: { name: string; status?: "online" | "away" }) {
  return <span data-status={props.status ? STATUS_TEXT[props.status] : ""}>{props.name}</span>;
}
"#,
            ),
            (
                "pages/index.tsx",
                r#"
import { googleFontsHref } from '../themes';
import { Avatar } from '../ui/avatar';
export default function Page() {
  return <main data-fonts={googleFontsHref()}><Avatar name="Ada" status="online" /></main>;
}
"#,
            ),
        ],
        "pages/index.tsx",
    );
    assert_eq!(declined, 0);
    assert_eq!(unsupported, 0);
    assert!(
        html.contains("data-fonts=\"https://fonts.example/family=Figtree:wght@400..700&amp;family=JetBrains+Mono:wght@400..600&amp;family=Mona+Sans:wght@400..900\""),
        "expected googleFontsHref to fold, got: {html}"
    );
    assert!(
        html.contains("data-status=\"Online\""),
        "expected var STATUS_TEXT to fold, got: {html}"
    );
}

#[test]
fn w4c_compound_imported_part_and_shared_helper_not_poisoned() {
    let (html, declined, unsupported) = render(
        &[
            (
                "ui/cx.ts",
                r#"
export function cx(...parts: Array<string | false | null | undefined>) {
  var out = "";
  for (var i = 0; i < parts.length; i++) {
    if (parts[i]) out = out ? out + " " + parts[i] : parts[i];
  }
  return out;
}
"#,
            ),
            (
                "ui/dialog.tsx",
                r#"
import { cx } from './cx';
export function DialogClose(props: { children?: any }) {
  return <button class={cx("kui-btn", "kui-close")}>{props.children}</button>;
}
"#,
            ),
            (
                "ui/alert-dialog.tsx",
                r#"
import { cx } from './cx';
import { DialogClose } from './dialog';
export function AlertDialog(props: { children?: any }) {
  return <div class={cx("kui-alert-dialog")}>{props.children}</div>;
}
AlertDialog.Cancel = DialogClose;
"#,
            ),
            (
                "ui/separator.tsx",
                r#"
import { cx } from './cx';
export function Separator() {
  var cls = cx("kui-sep", "kui-sep--h");
  return <div class={cls} />;
}
"#,
            ),
            (
                "pages/index.tsx",
                r#"
import { AlertDialog } from '../ui/alert-dialog';
import { Separator } from '../ui/separator';
export default function Page() {
  return <main><AlertDialog><AlertDialog.Cancel>No</AlertDialog.Cancel></AlertDialog><Separator /></main>;
}
"#,
            ),
        ],
        "pages/index.tsx",
    );
    assert_eq!(declined, 0);
    assert_eq!(unsupported, 0);
    assert_eq!(
        html,
        "<main><div class=\"kui-alert-dialog\"><button class=\"kui-btn kui-close\">No</button></div><div class=\"kui-sep kui-sep--h\"></div></main>"
    );
}

#[test]
fn w4c_unused_event_prop_stays_zero_js() {
    let files = [
        (
            "ui/button.tsx",
            r#"
export function Button(props: { href?: string; onClick?: () => void; children?: any }) {
  if (props.href) return <a href={props.href}>{props.children}</a>;
  return <button onClick={props.onClick}>{props.children}</button>;
}
"#,
        ),
        (
            "pages/static.tsx",
            r#"
import { Button } from '../ui/button';
export default function Page() {
  return <main><Button href="/docs">Docs</Button><Button>Plain</Button></main>;
}
"#,
        ),
        (
            "pages/interactive.tsx",
            r#"
import { Button } from '../ui/button';
export default function Page() {
  return <main><Button onClick={() => {}}>Click</Button></main>;
}
"#,
        ),
    ];
    let map: HashMap<String, String> = files
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let loader = MemLoader(map);
    let alloc = Allocator::default();
    let tiers = TierConfig::default();
    let ctx = IrContext::default();

    let mut set_static = ModuleSet::new();
    let e_static = set_static
        .add_entry(&alloc, "pages/static.tsx", &loader.0["pages/static.tsx"], &tiers)
        .expect("parse");
    set_static.load_imports(&alloc, &tiers, &loader);
    let ir_static = compile_page_in(&ctx, &alloc, &set_static, e_static, &[]).expect("compile");
    assert!(
        !ir_static.needs_client(),
        "static page with unused onClick prop must need zero client JS"
    );

    let mut set_int = ModuleSet::new();
    let e_int = set_int
        .add_entry(
            &alloc,
            "pages/interactive.tsx",
            &loader.0["pages/interactive.tsx"],
            &tiers,
        )
        .expect("parse");
    set_int.load_imports(&alloc, &tiers, &loader);
    let ir_int = compile_page_in(&ctx, &alloc, &set_int, e_int, &[]).expect("compile");
    assert!(
        ir_int.needs_client(),
        "page passing onClick handler must still hydrate"
    );
}
