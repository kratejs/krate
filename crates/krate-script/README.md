# krate-script

Page logic for the native renderer: a JavaScript engine with a DOM and web
platform layer over a `krate-doc` document, so that the hydration scripts
and the runtime Krate emits run unmodified and pages become interactive
without a webview. Experimental.

- Engine: QuickJS (quickjs-ng) through `rquickjs` 0.15 (MIT). One runtime
  and one context per document, on the thread that owns the document.
- `Script`: the engine of one document. `Embed`: what a viewer holds next
  to its document. `Page`: a document, its engine and what happens between
  documents (used by `krate-headless` and the tests).
- `krate-headless`: a page with its scripts and no window, driven by the
  control line protocol of `krate-doc` plus `eval`, `console`, `advance`,
  `idle`, `goto`, `boxes`, `select`, `gc`, `heap`.
- `SURFACE.md`: every DOM and platform member Krate's client code touches,
  with what is implemented here (generated, see `tools/scriptdiff`).
- The differential tests against Chromium are `tools/scriptdiff`.

```sh
cargo build -p krate-script
cargo test -p krate-script
target/debug/krate-headless --root <dist> --page index.html
```

## What is Rust and what is JavaScript

Rust (`natives.rs`, `parse.rs`, `loader.rs`): everything that touches the
document. About 117 functions, most of which take node ids: tree navigation and
mutation, attributes, HTML parsing and serialization, selector matching
(Stylo's, so results agree with the cascade), form control state, focus,
layout reads (which flush style and layout first, as in a browser),
computed style, inline style, scrolling, URL parsing (the `url` crate),
module loading, requests, storage, history.

JavaScript (`src/js`, one function scope, evaluated before the page's
scripts): everything that is pure logic or only shapes what scripts see.
The class hierarchy of nodes and elements with its reflected attributes,
collections, `classList`, `dataset`, the event classes and the dispatch
algorithm, activation behaviour (what a click does), form submission and
validation, `MutationObserver`, `ResizeObserver` and `IntersectionObserver`
bookkeeping, `TreeWalker`, `Range`, timers and the task queue,
`requestAnimationFrame`, `location` and `history`, `Storage`, `matchMedia`,
`URLSearchParams`, `TextEncoder` and `TextDecoder`, streams, `Headers`,
`Request`, `Response`, `fetch`, `XMLHttpRequest`, `console`,
`structuredClone`, SVG path measuring, and the order in which a document's
scripts run.

A node crosses the boundary as a number: the engine's node id (slot and
version in one value). No string or handle object is made per call.

## Wrapper identity and lifetime

A node has at most one wrapper object at a time, found through a table
from node id to `WeakRef`. Scripts store state on wrappers (Preact's
`__k`, the runtime's handler tables, listeners), so a wrapper must live as
long as its node is reachable, and a DOM tree is reachable as a whole: a
child reaches its parent and the parent its children.

The scheme: every tree has a group, a `Set` holding the wrappers of its
nodes, and every wrapper holds its group. Reaching one wrapper therefore
keeps all wrappers of its tree, exactly the way reaching one node of a DOM
tree keeps the tree. The group of the document's tree is rooted in the
platform layer, so wrappers of connected nodes never die.

- Insertion moves the wrappers of the inserted subtree into the group of
  the tree they join; removal gives the removed subtree a group of its own.
  The native side reports which nodes of a subtree have wrappers, so the
  cost is proportional to those, and a move inside one tree costs nothing.
- A subtree that leaves the document with no wrapper inside is freed at
  once (the common case for content a script replaces).
- A detached tree whose wrappers become unreachable is collected by the
  engine's garbage collector; a `FinalizationRegistry` tells the native
  side, which frees the tree's nodes once no wrapper is left in it. The
  contents of a template are freed with the template.
- Node ids are versioned, so a stale id never names another node.

`tests/dom.rs` (`wrappers_are_stable_and_collected`) covers identity, an
expando that survives a collection, a tree kept alive through a child, and
500 dropped trees leaving no detached root behind.

## One event path

Input reaches the document as before (`Doc::pointer_down`, `key_down`,
...). The engine turns it into DOM events; for each, `krate-doc` runs the
host's Rust listeners and then calls the script hook
(`Doc::set_script_hook`), once per event, before the default action. The
hook builds the event object and runs capture, target and bubble over the
script listeners, with a microtask checkpoint after each listener when the
event came from input. Its answer says whether the default was prevented
and whether the script side already ran the default action.

`dispatchEvent` and `click()` run the same dispatch function. When the
host registered listeners of its own, an event of a type the engine knows
goes through the engine's dispatcher first, so host and script listeners
see it in one order (`tests/dom.rs`, `host_listeners_see_script_events`);
otherwise that trip is skipped.

Activation is done on the script side, because its order is observable: a
checkbox or radio button changes before the click listeners run and
changes back when one prevents the default, then `input` and `change`
fire; a label forwards to its control; a submit button validates, fires
`submit` and navigates; a link navigates; a summary toggles its details.
Text fields get `input` per edit (with `inputType` and `data` derived from
the key that is down) and `change` when they lose the focus or Enter is
pressed, which also submits the form.

## Navigation and teardown

A same-document navigation (a fragment, `pushState`, `history.back()`
within the document) stays in the engine: `hashchange` and `popstate`,
scroll restoration unless the page set it to manual. Anything else is a
request to the embedder (`Script::take_navigation`): it loads the next
document and attaches a new engine. The old `Script` is told (`pagehide`),
detached and dropped; dropping it frees the QuickJS runtime with every
object the page made, and the old `Doc` is dropped with all its nodes, so
nothing of the old page can leak into the new one. What carries over is
the `Session`: the history entries (with scroll offsets), `sessionStorage`,
`localStorage` (in a file when the embedder names a directory) and
cookies.

## Document scripts

After the parser has finished, scripts run in the order the HTML standard
gives the cases Krate emits: classic scripts in document order (inline and
`src`), then `defer` and module scripts in order, `DOMContentLoaded`,
`async` scripts, `load`. `type="importmap"` feeds the module resolver;
`import()` and `import.meta.url` work; a script element a script inserts
runs, in insertion order when its `async` is false.

Differences from a browser: the document is parsed completely before the
first script runs (no `document.write`, and a script in the head sees the
body); the main document is parsed with scripting off, so `noscript` holds
elements; there is no doctype node.

## Globals that are deliberately not there

So that feature detection takes the honest branch: `customElements`,
`attachShadow`, `startViewTransition`, `Element.animate`, the Navigation
API, `scheduler`, `EventSource`, `WebSocket`, `Worker`,
`BroadcastChannel`, `indexedDB`, `caches`, `serviceWorker`,
`PerformanceObserver`, `Notification`, `FileReader`, `crypto.subtle`,
`navigator.userAgentData`, `navigator.connection`, and
`HTMLScriptElement.supports('speculationrules')` answers false. QuickJS
has no `WebAssembly` and no `Intl`. `SURFACE.md` lists each with its
reason, next to what is only partly implemented.

## Known limits

- Layout the engine does not have shows through script reads: the top
  layer of popovers and modal dialogs (`krate_doc::toplayer`) raises its
  elements with Chromium's styles but is not a layer of its own for
  painting and has no `::backdrop`, and a `select` is drawn from its
  `selected` attributes whatever the script chose.
- The selection and caret of a text field are not readable, and
  `setSelectionRange` does not move the visible caret.
- No `transitionend` or `animationend` events.
- `relatedTarget` is null on events from input.
- The platform layer is compiled for every document (about 30 ms); it is
  not cached as bytecode.
- A node id is exact in a JavaScript number while its slot has been reused
  fewer than two million times.
