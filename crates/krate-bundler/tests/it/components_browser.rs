//! Components of @krate/components in a browser (KRATE_BROWSER, or
//! Chromium under KRATE_REQUIRE_E2E=1): what they do after hydration.

use crate::common::*;
use crate::react::{assert_clean, browser, smoke};

/// A project that links the component library and the runtime.
fn components_project(name: &str) -> std::path::PathBuf {
    let root = project(name);
    write(
        &root,
        "package.json",
        r#"{"name":"components-fixture","private":true,"type":"module"}"#,
    );
    link_package(
        &root,
        "@krate/components",
        &repo().join("packages/components"),
    );
    link_package(
        &root,
        "@krate/primitives",
        &repo().join("packages/primitives"),
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    root
}

/// The digit boxes of an OTP field own what is typed into them: their
/// `value` is computed once from the initial code, so it is the field's
/// initial value and not a controlled one the runtime restores.
#[test]
fn otp_field_keeps_typed_digits() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = components_project("otp-field");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { OTPField } from "@krate/components";
import { createSignal } from "@krate/runtime";
export default function Page() {
  const [done, setDone] = createSignal("none");
  return <main><OTPField length={4} onComplete={(v) => setDone(v)} /><p id="done">{done()}</p></main>;
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let digits =
        "Array.from(document.querySelectorAll('.krate-otp-field-input'), (e) => e.value).join(',')";
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "type": ".krate-otp-field-input", "keys": "1234" },
            { "eval": digits, "is": "1,2,3,4" },
            { "text": "#done", "is": "1234" },
            { "reload": true },
            { "fill": ".krate-otp-field-input >> nth=0", "value": "ab" },
            { "eval": digits, "is": "a,b,," },
        ]}]),
    );
    assert_clean(&r);
}

/// Overlays of a page reached by client navigation work as on a full load:
/// the router runs the page's keyboard and ARIA enhancer, so a controlled
/// dialog opens from its signal and reports onOpenChange.
#[test]
fn controlled_dialog_after_client_navigation() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = components_project("dialog-navigation");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from "@krate/runtime";
export default function Home() {
  const [n, setN] = createSignal(0);
  return <main><button id="inc" onClick={() => setN(n() + 1)}>{n()}</button><Link href="/overlay/" id="go">Overlay</Link></main>;
}"#,
    );
    write(
        &root,
        "src/pages/overlay.tsx",
        r#"import { createSignal } from "@krate/runtime";
import { Dialog } from "@krate/components";
export default function Overlay() {
  const [open, setOpen] = createSignal(false);
  const [changes, setChanges] = createSignal(0);
  return (
    <main>
      <button id="open" type="button" onClick={() => setOpen(true)}>Open</button>
      <span id="state">{open() ? "open" : "closed"}</span>
      <span id="changes">{changes()}</span>
      <Dialog open={open()} onOpenChange={(next: boolean) => { setOpen(next); setChanges(changes() + 1); }}>
        <Dialog.Content value="c">
          <Dialog.Title>Controlled dialog</Dialog.Title>
          <Dialog.Close>Close</Dialog.Close>
        </Dialog.Content>
      </Dialog>
    </main>
  );
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let title_visible = "(() => { const t = [...document.querySelectorAll('h2,[class*=title]')].find((e) => e.textContent.trim() === 'Controlled dialog'); return !!t && t.getClientRects().length > 0; })()";
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "click": "#inc" },
            { "click": "#go" },
            { "wait": "#open" },
            { "eval": "location.pathname", "is": "/overlay/" },
            { "eval": title_visible, "is": false },
            { "click": "#open" },
            { "text": "#state", "is": "open" },
            { "eval": title_visible, "is": true },
            { "text": "#changes", "is": "1" },
        ]}]),
    );
    assert_clean(&r);
}

/// A controlled dialog gives the page back each time it closes: the inputs of
/// its scope only start as they were rendered, and a new render of the dialog
/// leaves them as they are.
#[test]
fn controlled_dialog_gives_the_page_back() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let root = components_project("dialog-inert");
    // The class component brings the whole runtime.
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Component, useState } from "react";
import { Dialog } from "@krate/components";
class Title extends Component {
  render() { return <h1>Page</h1>; }
}
export default function Page() {
  const [open, setOpen] = useState(false);
  return (
    <main>
      <Title />
      <button id="open" type="button" onClick={() => setOpen(true)}>Open</button>
      <span id="state">{open ? "open" : "closed"}</span>
      <Dialog open={open} onOpenChange={setOpen}>
        <Dialog.Content value="c">
          <Dialog.Title>Controlled</Dialog.Title>
          <Dialog.Close>Close</Dialog.Close>
        </Dialog.Content>
      </Dialog>
    </main>
  );
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let taken = "document.querySelectorAll('[inert]').length > 0 && document.documentElement.style.overflow";
    let round = [
        serde_json::json!({ "click": "#open" }),
        serde_json::json!({ "text": "#state", "is": "open" }),
        serde_json::json!({ "eval": taken, "is": "hidden" }),
        serde_json::json!({ "click": ".krate-dialog-close" }),
        serde_json::json!({ "text": "#state", "is": "closed" }),
        serde_json::json!({ "eval": taken, "is": false }),
    ];
    let steps: Vec<serde_json::Value> = round.iter().chain(&round).cloned().collect();
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": steps }]),
    );
    assert_clean(&r);
}

/// The unstyled package must work without the theme. A native modal above
/// another layer owns Escape until the modal has closed.
#[test]
fn unstyled_palette_above_dismissable_layer() {
    if !runtime_built() {
        return;
    }
    let Some(browser) = browser() else {
        return;
    };
    let root = components_project("primitives-palette");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Checkbox, CommandDialog, DismissableLayer } from '@krate/primitives';
export default function Page() {
  return <main>
    <Checkbox>Accept</Checkbox>
    <DismissableLayer onDismiss={() => document.body.dataset.closed = 'yes'}>Layer</DismissableLayer>
    <CommandDialog items={[{value:'home',label:'Home'}]}>Palette</CommandDialog>
  </main>;
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "eval": "getComputedStyle(document.querySelector('.krate-checkbox-input')).opacity", "is": "1" },
            { "press": "Control+k" },
            { "wait": "dialog input" },
            { "press": "Escape" },
            { "until": "!document.querySelector('dialog').open" },
            { "eval": "!!document.body.dataset.closed", "is": false },
            { "press": "Escape" },
            { "until": "document.body.dataset.closed === 'yes'" },
        ]}]),
    );
    assert_clean(&r);
}
