//! Regression tests for live-spread attribute ordering (w4b).

#[test]
fn w4b_live_spread_emits_spread_el_not_deferred_ref() {
    let source = r#"
export function CommandPalette(props: { id: string }) {
  return (
    <div data-kui-command="">
      <button type="button" class="kui-command__trigger" aria-controls={props.id} {...{ popovertarget: props.id }}>
        Search
      </button>
      <script>{"window.__seen = document.querySelector('.kui-command__trigger')?.getAttribute('popovertarget');"}</script>
    </div>
  );
}
"#;
    let m = krate_renderer::client::compile_module("palette.tsx", source).expect("compile");
    assert!(
        m.client.contains("spreadEl"),
        "expected spreadEl helper in client imports: {:?}\n{}",
        m.client,
        m.code
    );
    assert!(
        !m.client.contains("spreadRef"),
        "live spread on DOM element must not use deferred spreadRef: {:?}\n{}",
        m.client,
        m.code
    );
    assert!(m.code.contains("$$spreadEl("), "{}", m.code);
}

#[test]
fn w4b_live_spread_preserves_explicit_ref() {
    let source = r#"
export function Trigger(props: { id: string; btnRef: any }) {
  return (
    <button class="kui-command__trigger" {...{ popovertarget: props.id }} ref={props.btnRef}>
      Search
    </button>
  );
}
"#;
    let m = krate_renderer::client::compile_module("trigger.tsx", source).expect("compile");
    assert!(m.client.contains("spreadEl"), "{}", m.code);
    assert!(m.client.contains("ref"), "{}", m.code);
    assert!(m.code.contains("$$spreadEl("), "{}", m.code);
    assert!(m.code.contains("ref: $$ref("), "{}", m.code);
}

#[test]
fn w4b_spread_el_applies_attributes_before_ref_commit() {
    let prelude = include_str!("../../src/client/prelude.js");
    // Verify the helper exports and synchronous applySpread wiring exist in prelude.js.
    assert!(prelude.contains("export function spreadEl("));
    assert!(prelude.contains("applySpread(el, view)"));
    assert!(prelude.contains("applySpread(v, view)"));
}

/// `<Form action={save}>` spreads its props onto the form: calling the
/// function to read a value would run the action, again and again when it
/// changes state.
#[test]
fn a_form_action_in_a_spread_is_bound_and_not_called() {
    let prelude = include_str!("../../src/client/prelude.js");
    let apply = prelude.split("function applySpread(").nth(1).unwrap();
    let apply = apply.split("\n}\n").next().unwrap();
    let bind = apply
        .find("bindSpreadAction(el, view, key)")
        .expect("bound");
    assert!(bind < apply.find("value()").unwrap(), "{apply}");
}

#[test]
fn a_changing_default_value_of_a_textarea_stays_live() {
    let source = r#"
import { useState } from "react";
export function Note() {
  const [text, setText] = useState("a");
  return <form><textarea name="n" defaultValue={text} /><button onClick={() => setText("b")}>x</button></form>;
}
"#;
    let m = krate_renderer::client::compile_module("note.tsx", source).expect("compile");
    assert!(m.code.contains("defaultValue: () =>"), "{}", m.code);
    let fixed = krate_renderer::client::compile_module(
        "fixed.tsx",
        "export function Note() { return <textarea defaultValue=\"a\" onInput={() => {}} />; }",
    )
    .expect("compile");
    assert!(
        !fixed.code.contains("defaultValue: () =>"),
        "{}",
        fixed.code
    );
}
