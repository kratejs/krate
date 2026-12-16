# Krate Rust Migration Plan (`feat/rust`)

This document tracks the progressive rewrite of Krate's two Go packages
(`packages/compiler` and `packages/native`) into the Cargo workspace under
`crates/`. All 20 TypeScript/JS/TSX packages (`@krate/runtime`, `@krate/app`,
`@krate/components`, `@krate/auth`, `@krate/react-oracle`, themes, etc.) stay
intact and serve as the live compatibility oracle throughout the migration.

## Architectural Principles

1. **Coexist until 100% parity:** `crates/` builds `krate-rs` alongside the Go
   `krate` binary so every stage can run automated Go-vs-Rust differential
   checks (`pnpm test:standalone`, `pnpm test:collections`, `@krate/react-oracle`,
   Playwright conformance, the 5 OSS apps, and a large private app).
2. **Per-page arenas, zero GC:** Parse TSX with `oxc_allocator` + `oxc_parser`,
   lower into a per-page arena IR (`bumpalo`), render HTML/JS, and drop the
   entire page arena in O(1) on completion.
3. **Open AST & decoupled bundler:** `oxc_*` owns parsing, semantic/scope
   tables, resolution, and single-file transforms/minification. Bundling
   (islands, chunks, SSR bundles) stays behind `krate-bundler::Bundler` so
   Rolldown or a lean `oxc`-based bundler can be swapped without touching IR.
4. **Direct OS bindings for native:** `krate-native` uses `objc2` (macOS),
   `gtk4`/`webkit6` (Linux), and `windows`/`webview2-com` (Windows) directly—no
   `tao`/`wry` wrapper.
5. **Go components & Go plugins removed:** Deprecated in `v0.6.0` (`dc94fb82`)
   and removed completely in the Rust version—no Go component compilation, no
   Go plugin gRPC/SDK (`pluginsdk`), no `go:init`, and no `gohost` bridge. JS
   plugins run via `rquickjs`, and native compiled plugins target WASM
   (`wasmtime` or `wasmi`).

---

## Stage-by-Stage Plan

### Stage 0: Workspace Scaffold & CI Wire-up (Complete)
- **Crates:** Root `Cargo.toml` + 11 workspace crates (`krate-diag`,
  `krate-config`, `krate-frontend`, `krate-css`, `krate-ir`, `krate-renderer`,
  `krate-bundler`, `krate-build`, `krate-tools`, `krate-native`, `krate-cli`).
- **Exit gate:** `cargo check --workspace`, `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings`, `krate-rs --version`.

### Stage 1: Diagnostics, Escaping, Config & `jseval` (Complete)
- **Crates:** `krate-diag` (diagnostics, code registry, `escape`), `krate-jseval`
  (new: embedded evaluator; its own crate because `krate-config` needs it and
  `krate-build` depends on `krate-config`), `krate-config` (config, `environ`),
  `krate-cli` (`krate-rs config`).
- **Go reference:** `internal/diag`, `internal/escape`, `internal/config`,
  `internal/environ`, `internal/jseval`, `packages/native/jsruntime` (polyfills).
- **Dependencies:** `serde`, `serde_json`, `rquickjs`, `oxc_*` (parser,
  semantic, transformer, codegen), `oxc_resolver`, `regex`, `url`.
- **Done:**
  - `krate-diag`: all registered `KRxxxx` codes, `Diagnostic` text and JSON
    forms, and every escape function, checked against fixtures dumped from Go
    (`crates/krate-diag/scripts/regen.sh`). The diagnostics reference page is
    rendered from the Rust registry and compared with the docs.
  - `krate-jseval`: QuickJS with native ES modules (no bundling). Each file
    is compiled with oxc (TS/TSX, JSX automatic runtime), resolved with
    `oxc_resolver` plus the `@krate/*` rules, CommonJS interop with sync
    `require`, Node shims (`node:path`, `url`, `fs`, `os`, `process`), web
    polyfills copied from `jsruntime/webapi`, and memory/time limits.
  - `krate-config`: the Go config model with Go's JSON encoding (field order,
    omitempty, sorted maps, float format, HTML-safe escaping), defaults,
    `extends`, the static fallback on `oxc_parser`, validation and unknown-key
    warnings, tsconfig paths, `.env` modes and `envDir`, the JSON Schema,
    `checks` validation (`check.FromMap`) and built-in plugin option warnings.
  - Decorators: legacy TypeScript decorators lowered by oxc when the nearest
    tsconfig (esbuild's lookup rules) sets `experimentalDecorators`, with
    esbuild's class-field semantics; Krate tier decorators (`@server`,
    `@client`, ...) blanked as in Go (`krate_jseval::tiers`).
  - `krate-rs config [dir] [--config] [--mode] [--schema]` with Go's output.
- **Exit gate (met):** `node scripts/rust-config-parity.mjs <go-krate> <krate-rs>`
  matches Go's `krate config` (stdout, stderr, exit code) and `--schema` on all
  repo projects, the 5 OSS apps and the private app; `cargo test -p
  krate-config` checks 78 edge-case fixtures against goldens generated from Go
  (`crates/krate-config/scripts/gen-golden.mjs`).
- **Deferred:**
  - The Node/Bun worker pool, the esbuild `Bundle` API, marker and Cloudflare
    shim plugins, and React default-namespace forwarding: these move to Stage
    6, the bundler boundary.
  - Windows path semantics in `krate-config`.
- **Known differences:**
  - Config input is limited to 64 MiB per regular file and JSON nesting to 256 levels.
  - Thrown-error stack frames point at source positions, not bundle positions.
  - A dynamic `import()` is resolved when it runs, not ahead of time.
  - oxc syntax messages beyond the common ones are worded differently. The
    location and hint still match.
  - Where Go iterates a map in random order, Rust uses sorted order.
  - TC39 (standard) decorators are not lowered: oxc 0.163 only has legacy and
    preserve modes. Go fails on them too, except when `useDefineForClassFields`
    is false or the tsconfig target is below ES2022, where esbuild lowers them.

### Stage 2: TSX/TS/JS Frontend (`oxc_*`) (Complete)
- **Crates:** `krate-frontend`.
- **Go reference:** `internal/lexer`, `internal/parser`, `internal/resolver`, and
  the import, directive and route-export discovery in `internal/bundler`,
  `internal/build`, `internal/inlineaction` and `internal/tsstrip`.
- **Dependencies:** `oxc_allocator`, `oxc_ast`, `oxc_ast_visit`, `oxc_parser`,
  `oxc_semantic`, `oxc_codegen` (workspace-pinned, all one version).
- **Done:**
  - `parse`: arena-backed parsing with semantic early errors and scope/symbol
    tables. File types map to parse options as Go's lexer does (JSX off only
    in `.ts`/`.mts`/`.cts`). Errors become `krate_diag::Diagnostic` in Go's shape.
  - `print`: oxc_codegen with BigInt literals printed as written.
  - `resolve`: a direct port of `internal/resolver` and the bundler's specifier
    resolution: conditions, `exports`/`imports`, tsconfig `paths`, Krate
    package rules, symlinks/junctions. It is not built on `oxc_resolver`,
    because Go's rules differ from Node's in several places.
  - `graph`: imports and re-exports with type-only elision, exports,
    `"use client"`/`"use server"` and comment/body tier directives, route
    exports with their static values (`config`, `revalidate`, `dynamic`,
    `maxDuration`, `generateStaticParams`, metadata, route handlers, ...),
    and `discover_graph` over resolved local imports.
- **Exit gate (met):** `cargo test -p krate-frontend --test conformance` passes
  every one of the 1126 cases in Go's `internal/conformance` baseline (Rust
  passes 1139 of 1145; the 2 failures fail in Go too). The esbuild oracle is
  the Node package, proven byte-identical to Go's esbuild normalization on all
  2290 normalizations. Resolver (572 cases), graph and route goldens (291
  files) match Go, regenerated with `crates/krate-frontend/scripts/regen.sh`;
  the five OSS apps match Go file by file and walk by walk.
- **Known differences:**
  - See Stage 3 for the enum and namespace rename comparison.
  - The script/module goal: like TypeScript, Rust treats any file with
    import/export as a strict module, where Go's JS mode stays sloppy.
  - Type-only import elision always applies in TS files. Go keeps value
    imports when it falls back to esbuild.
  - MDX imports are not followed yet; that belongs to Stage 8.
  - Go's Windows-only `filepath.Join` special cases are not reproduced.

### Stage 3: CSS Pipeline (exact port of Go's CSS, Tailwind, `csssignals`) (Complete)
- **Crates:** `krate-css`, plus a rename pass in `krate-frontend`.
- **Go reference:** `internal/css`, `internal/csssignals`, `internal/sigutil`,
  and `internal/parser/tsrename.go`.
- **Decision:** Go's CSS code is its own string-based pipeline, not a library.
  It is ported byte for byte instead of switching to `lightningcss`, so CSS
  output stays identical to Go and the later output gates stay byte
  comparisons. `lightningcss` can come later as an opt-in minifier once Rust
  is the reference.
- **Done:**
  - Core CSS: minifier, dedupe, CSS Modules, `@import` inlining and hoisting,
    `url()` rewriting, parts, compat splits, syntax checks. Every function has
    a `&str` form and a `_bytes` form, so invalid UTF-8 behaves as in Go.
  - Tailwind v3/v4: scanner, generator, utilities, variants, theme, preflight,
    `@apply`/`@utility`/`@custom-variant`, config loading (QuickJS through
    `krate-jseval`, or Go's static text scan). It is about 4-7x faster than Go
    on real projects.
  - `signals`: CSS signals analysis and stylesheets, run on the oxc AST
    through a view that reproduces the Go AST shapes it depends on.
  - `krate_frontend::rename`: Go's TypeScript shadowed-name rename (`tab` to
    `tab2`), applied by `parse()` on TS files as Go does. Stage 4 needs it too.
- **Exit gate (met):** goldens dumped from Go (`crates/krate-css/scripts/
  regen*.sh`, `crates/krate-frontend/scripts/regen-rename.sh`):
  - every repo `.css` file and 644 edge cases through the core functions;
  - every Go Tailwind test and golden, 6k+ class checks, plus 532k synthetic
    classes in an ignored test;
  - end-to-end Tailwind output for `examples/`, the 5 OSS apps and the private
    app;
  - CSS signals on 253 components;
  - rename on 246 files.
  CSS goldens match byte for byte. Rename checks compare source offsets and
  spellings where Go parses and renames the file. Go parser rejections are
  counted separately and supported fallback cases have explicit Rust expectations.
  For lowered enums and namespaces Rust keeps the declaration spelling and
  records the renamed closure separately. In enum_refs.ts Rust retains the
  E2 reference at offset 70 where Go folds the expression.
- **Known differences:**
  - Inputs that panic in Go return normally in Rust.
  - Where Go iterates a map in random order (composes cycles), Rust uses
    sorted order.
  - Go's Tailwind theme maps leak `@theme` writes into its config cache across
    dev rebuilds; Rust clones them.

### Stage 4: Arena IR, Static Eval & Signal Analysis (Complete)
- **Crates:** `krate-eval` (static evaluator), `krate-ir`.
- **Go reference (behaviour only):** `internal/irtree`, `internal/jsvalue`,
  `internal/annotator`. From this stage on, Go is a guide to what must be
  supported, not a spec. The Rust code works directly on the oxc AST and
  `oxc_semantic` with standard JS semantics and idiomatic Rust types. It does
  not reproduce Go parser quirks or Go's string-keyed name maps.
- **Concurrency model:** one `oxc_allocator::Allocator` per page (AST, IR and
  evaluator values live in it and are dropped together). Pages compile in
  parallel with `rayon`, with each worker thread owning its page's arena.
  Cross-page data (config, resolved module graph, caches) is immutable and
  shared as `Arc`, or kept in synchronized caches. There is no unsynchronized
  global state. Output must not depend on thread count or scheduling.
- **Scope:**
  - `krate-eval`: a build-time JS evaluator over oxc expressions and
    statements. It may decline, returning unknown, but must never produce a
    value that differs from JavaScript. Values are a Rust enum, and regexes
    use an ECMAScript-compatible engine.
  - `krate-ir`: component discovery and tier classification (directives, file
    conventions, config), with reactivity tracked through `oxc_semantic`
    symbols and references. Shadowing falls out of scopes, with no rename pass.
  - Lowering into per-page arena IR nodes: elements, fragments, dynamic
    text/attrs/spreads, `<Show>`/`<For>`/keyed lists, components, slots,
    layouts, client island boundaries, and the built-in tags `<Head>`,
    `<Image>`, `<Icon>`, `<Link>`, `<Script>`, `<Style>`, `<Suspense>` and
    `<SyntaxHighlight>`.
  - A static serializer of the IR's initial render, for the differential gate.
    Full hydration codegen is Stage 5.
- **Done (`krate-ir`):**
  - Analysis on the semantic node store: components are functions and arrows
    that return JSX and are capitalized or default-exported, seen through
    `memo`/`forwardRef`, exported (`export`, `export { .. }`, default) or
    nested. Tiers come from `async` (runtime), tier decorators, `"@tier"`
    body strings, `"use client"`, `// @tier` comments, file names and config;
    interactivity (state, effects, refs, event props, unknown hooks) decides
    whether a client component hydrates. React, Preact and Krate APIs are
    recognized by import symbol, never by bare name.
  - Reactivity: a memoized per-symbol summary of what a binding reads (its
    initializer and every assigned value; everything a function body reads).
    Sources are state hook calls (by call span: `useState`, `useReducer`,
    `createSignal`, stores), `useContext`/`Ctx.use()` calls and props
    (`props.x` and destructured names). Setters carry nothing.
    Shadowing comes from scopes; the Stage 3 rename pass is not used.
  - Lowering runs the components with `krate-eval`. React and Krate imports
    are bound to host functions with initial-render semantics: state hooks
    register a cell per instance and call site, context reads take the
    nearest lowered provider, effects do not run, setters decline. The lazy
    JSX values the components return are walked in the scope that created
    them, so slots and render props see their caller's bindings. Abstract
    dependencies resolve against the instances on the lowering stack.
    Components the evaluator cannot run are lowered from their return
    expression with their props bound, and are marked partial.
  - IR (`ir.rs`), all `Copy` and arena-allocated next to the AST: elements
    with static or dynamic attributes (with the React rule codegen applies),
    unexpanded spreads, event/ref bindings and inner HTML; static and dynamic
    text; markup-valued expressions; `&&`/`||`/`??`/ternary/`<Show>`
    conditionals with the branch taken; `.map`/`<For>` lists with keys;
    component instances with props, tier and island or runtime boundary
    (with serialized island props); slots; layouts; external (imported)
    components; and the built-in tags, whose `render` is what the build knows
    now and whose `data` is the hook for image and icon processing. Slot ids
    are assigned in document order.
  - `html`: React DOM's server rules (`dom.rs`): attribute names and
    aliases, booleans, enumerated and numeric attributes, URL sanitizing,
    `style` objects, void and raw-text elements, the leading newline of
    `<pre>`/`<textarea>`, select/option/textarea/input values and
    `dangerouslySetInnerHTML`. Optional hydration markers (`<!--k:sN-->`,
    `data-k`) are never written inside text-only elements.
- **Exit gate (met):**
  - `krate-eval`: the Node differential enforces per-category floors for
    exact matches. Of 20,828 cases, 17,208 matched exactly and 3,620 declined
    (17.4%, including 626 partial results). There were no mismatches.
  - `krate-ir`: all 117 React differential fixtures are DOM-equivalent to
    React 19 (golden from `crates/krate-ir/scripts/render-reactdiff.mjs`),
    with and without markers; the divergence list is empty and the test
    fails on any unlisted divergence or stale entry.
  - IR snapshots (`crates/krate-ir/tests/snapshots`) for state, signals,
    Show/For, shadowing, props through components and slots, form controls,
    tiers, `"use client"`, built-ins and layouts.
  - The fixtures and snapshot cases compile identically on 1, 2, 4 and 8
    rayon threads.
  - Smoke over `examples/src`, `packages/web/src` and
    `packages/components/src`: 158 files, 360 components, no panics; 223
    lower fully, 132 partially (mostly calls of imported helpers and CSS
    signal APIs at render time), 5 hit unsupported constructs (class
    components, `React.lazy`, an undefined tag).
- **Not yet supported (later stages):** CSS signal handles
  (`createCSSToggle` and friends) as values; lowering across modules
  (imported components stay `External` until the bundler boundary);
  React's hoisting of `<title>`/`<meta>`/`<link>`; image, icon and
  syntax-highlight processing; form actions. (Class components,
  `React.lazy` and `useId` were added in Stage 5.)

### Stage 5: HTML & Hydration Codegen (Complete)
- **Crates:** `krate-renderer` (and fixes in `krate-ir`, `krate-eval`).
- **Go reference (behaviour only):** `internal/renderer`, the client-JS parts
  of `internal/irtree` and `internal/bundler/react_*.go`. The contract is
  `@krate/runtime` itself; Go's output shapes were only read to learn the
  protocol.
- **Design:**
  - `client::compile_module` compiles a module's React components (oxc
    parse, TypeScript strip with `oxc_transformer`, a `VisitMut` lowering on
    `oxc_semantic` symbols, `oxc_codegen`). Components run once: state hooks
    are `createSignal(.., krateHookState)`/`createReducer`, render values are
    `krateDerived` getters with the component's re-render triggers, effects
    are `createEffectDeps` hook effects (errors guarded to error boundaries),
    reads of reactive bindings become getter calls, destructured props stay
    live reads of the props object, custom hooks take getter arguments and
    return derived values. Class components run on the runtime's class
    controller (`__krateClass`).
  - JSX becomes `h()` calls whose changing attributes are bindings. Component
    elements are descriptions (`el`) instantiated where they are placed, so
    the instance tree, context (looked up through instances) and error
    boundaries follow React's tree. Conditionals select a branch and rebuild
    only when it changes, same-type branches merge into one element (KR8360
    when they cannot), `.map` children are keyed `krateList`s, and a region
    re-render binds the new render to the nodes it has (the runtime's
    adoption), keeping same-type elements as React keeps them.
  - Generated modules import the runtime as `krate:runtime` and a small
    helper module (`client/prelude.js`) as `krate:client`; the bundler maps
    both. `client::hydration_entry` hydrates `#root` by adopting the server
    markup (`withVNodes` + `adoptValue`).
  - `html::render_page` writes krate-ir's initial render with the only
    markers adoption needs: list rows (`<!--k:ID:KEY-->`) and Suspense
    content. krate-ir now lowers every `.map` child as a list.
  - Trimming: `runtime::RuntimeUsage` is the runtime names a page's modules
    import plus those its helpers reach (resolved by scope in the prelude);
    `features()` maps them to the prebuilt pieces of `krate-features.json`,
    `esm_entry()` to the ES modules of a tree-shaken runtime.
  - `render_pages` renders pages on rayon workers with per-page arenas;
    output is identical for any thread count.
- **Exit gate (met):**
  - Browser differential against React 19 in Chromium
    (`KRATE_BROWSER=chromium cargo test -p krate-renderer --test
    browser_differential`), on the Go test's fixtures and `run.mjs`
    unchanged: 181 fixtures, 175 match (171 in the browser, 8 build
    diagnostics), 4 listed P2 divergences of the Go list's kinds
    (`hook_usecallback_identity` render-count, `ref_callback_inline_list_reorder`
    ref-callback, `action_state_sequence` and `optimistic_overlapping_actions`
    entanglement) and 2 server-action fixtures deferred to Stage 9. Go lists
    8 divergences on the same corpus.
  - `TestTrimmedRuntimeBrowser` counterpart: `tests/trimmed_runtime.rs`
    checks minimal feature sets and runs pages against only the selected
    prebuilt pieces in Chromium.
  - Determinism on 1, 2, 4 and 8 threads; snapshots of generated client JS;
    krate-ir's React differential stays 117/117.
- **Stage 4 review fixes (in this stage):** JSX expressions run once at
  element creation (krate-eval keeps their results for the IR builder), a
  render-phase state update makes the component opaque instead of stale,
  `useOptimistic` keeps a function state, `useSyncExternalStore` needs a
  server snapshot, discovery follows returned local bindings, and child
  flattening has a page-level work budget.
- **Runtime protocol (fixed in `@krate/runtime`, used by the helpers):**
  - Ref timing: `h()` applies `ref` and a `select`'s `value`/`defaultValue`
    after the element's children (also when adopting).
    `krateRefsBatch(fn)` queues the refs registered meanwhile and attaches
    them when fn returns, in creation order (children before parents), once
    their element is in the document; `krateRefsCommit()` retries the ones
    still detached (Suspense reveal). Outside a batch refs attach at once.
  - Ref scopes: an attached callback ref runs in its own root under the
    element's component, so effects it creates live until it detaches.
  - Owner-based context: `krateProvide(key, value, owner?)` and
    `krateLookup(key, owner?)` on the component instances of `h()` and
    `krateWithOwner`; `krateProvideContext(ctx, get)` and
    `krateContextGetter(ctx)` (instance providers, then the stack
    `Provider`, then the default). No wrapper element. The helpers also
    find Suspense boundaries this way.
  - Bounded adoption: `AdoptCursor.end` stops claims (comments included)
    at a node; `adoptRange(value, start, end)` re-binds a region between
    its markers. List rows adopt within their markers too.
  - Unmount ownership: a component that returns an adoptable (region,
    list, portal) is unmounted with its first node, and the adoptable
    mounts or adopts under the component (`krateOwn(value, owner)`, which
    `h()` applies to every component's return value).
  - Unified owner tree (classes feature): `attachOwner(owner)` attaches a
    boundary-tree owner to the current component instance;
    `componentOwner()` finds the nearest one; `krateHandleError(err,
    instance?, name?)` routes to its boundaries. Hook effect errors, errors
    of effects created outside `runWithOwner` and the scheduler's update
    loop error go through it.
  - Update depth: effects.ts counts commits caused by the previous commit's
    layout setups and, past React's 50, drops the updating component's
    effects and reports "Maximum update depth exceeded" to its error
    boundary (or throws), so a boundary can catch it.
- **Server HTML for class components, `React.lazy` and `useId`:**
  - krate-eval: host functions can be constructors (`HostFunction::
    construct`), so a class can extend one; `super()` constructs through
    the host with `new.target`'s prototype.
  - Class components: `Component`/`PureComponent` are host constructors
    (React's prototypes: `isReactComponent`, `setState`, `forceUpdate`,
    `isPureReactComponent`), so constructors, `super(props)`, fields
    (arrow fields included) and methods run as JavaScript. Mounting follows
    react-dom/server: props without `ref` and with `defaultProps` for
    undefined ones, the `contextType`'s value (else `{}`), `new X(props,
    context)`, `props`/`state` (null when unset)/`context` assigned,
    `getDerivedStateFromProps` merged, `componentWillMount` with its queued
    `setState` calls (elsewhere `setState` is a no-op, as on the server),
    `render()`. No other lifecycle runs; error boundaries render their
    children (the server does not catch). A default-exported class can be
    a page. A `render()` that calls something unknown is lowered from its
    return expression with `this` bound (partial), like a function
    component.
  - `React.lazy` as React's static renderers render it: a thenable that
    settles inside `then` renders its module's default export; a promise
    (`import()`, `Promise.*`, `.then(..)`, `async`) never settles during
    the render, so the nearest `<Suspense>` renders its fallback (outside
    one the region is left to the client); a loader that throws or
    rejects, and a component that throws inside `<Suspense>`, also give
    the fallback. Suspense content is lowered before its fallback, as
    React renders it. A pending `import()` is recorded in
    `PageIr::lazy_imports` (the hook for loading the module, Stage 6).
  - `useId`: React's server ids (`_R_<tree id>_`, `H<n>` for later calls
    in a component) from Fizz's tree context: arrays of children fork it
    per child (JSX children, `.map` rows, nested arrays, holes counted), a
    component that called `useId` forks once for its output, overflow past
    30 bits as React does. `PageIr::server_ids` keeps them in call order;
    the hydration entry hands them to the same calls (`client/ids.js`), so
    the markup keeps its ids; later mounts get client ids (`_r_N_`).
  - Gates: krate-ir's React differential 137/137 (20 new fixtures in
    `crates/krate-ir/tests/fixtures/reactdiff`: class state, fields,
    defaultProps, getDerivedStateFromProps, contextType, nesting with
    function components, PureComponent, boundaries, componentWillMount, a
    class page; lazy resolved, in Suspense, imported, class and errors;
    useId in several components, nesting, lists, deep trees, Suspense).
    `tests/nojs.rs`: the server HTML of the 29 browser fixtures that use
    these features matches React's renderToStaticMarkup, 28 of them (one
    listed, below). The browser differential probes those pages (Suspense
    aside): hydration creates, removes and changes no element. Chromium:
    181 fixtures, 174 match, 5 listed P2: `hook_useid` is now
    `[id-format]`, because the page keeps React's server ids as a hydrated
    React page does while the oracle renders with createRoot (client ids);
    the Go list has the same entry.
- **Not yet done:**
  - Cross-module evaluation (Stage 6): a class or lazy loader that calls
    an imported function while mounting stays partial or opaque
    (`r18/class_derived_state`: `getDerivedStateFromProps` calls `log()`,
    listed in `nojs_divergences.json`). A lazy `import()` renders the
    fallback as React's static renderers do; rendering the module, as a
    streaming renderer would, needs the bundler and a client Suspense that
    keeps server content while the module loads.
  - Hydration hands server ids over in call order, so a region the build
    could not render (an unknown value that calls `useId` on the client)
    would shift them; `PageIr::ids` gives none then, and the page uses
    client ids.
  - Islands: a page hydrates as one root; per-island hydration (boundary
    markers are written) needs the bundler stage.
  - The old gate (`packages/benchmark/fixtures/krate`) needs multi-module
    bundling and moved to Stage 6.

### Stage 6: Bundler Boundary (Islands, Chunks & SSR Bundles)
- **Crates:** `krate-bundler`.
- **Go reference:** `internal/bundler`, `internal/build/serverbundle*.go`,
  `internal/build/clientboundary.go`, `internal/build/islandcss.go`.
- **Dependencies:** `rolldown` (or focused `oxc` bundler behind `Bundler` trait),
  `oxc_minifier`.
- **Scope:**
  - Runtime tiers, chosen per component and island, cheapest first:
    1. **Krate runtime.** Source components, including React source, compile
       to signals with no virtual DOM. Stages 4-5 do this for single modules,
       and here it extends across modules.
    2. **Preact island.** Compiled npm packages built against React (no
       source to transpile, e.g. `@radix-ui/react-*`) bundle into an isolated
       Preact island, server-rendered where possible and hydrated in place.
    3. **Real React island.** Only for libraries that need React itself
       (react-reconciler based, e.g. `@react-three/fiber`, `react-konva`, or
       listed in `react.islands`). These are client-rendered from one entry
       per page, and the React chunk is shared across the pages that need it.
    Each tier is chosen from what the code uses, never by default; a page with
    no tier 2 or 3 island ships the trimmed Krate runtime alone. Signal props
    bridge into islands.
  - Client island chunk splitting, shared runtime chunks, content-hashed asset
    imports (`/assets/<name>-<hash>.<ext>`), and `.krate/server-bundles/*.server.mjs`
    with React server shims, CSS module maps, and `WatchFiles` tracking.
- **Exit gate:**
  - Island + SSR bundle smoke tests, and `examples/` client hydration in
    Chromium.
  - DOM-equivalent output on `packages/benchmark/fixtures/krate`. This was
    moved here from Stage 5, because it needs multi-module bundling.
  - Tier selection tests. A pure source page loads no Preact or React. A
    compiled React package becomes a Preact island. A reconciler library
    becomes a real React island. The real-React and island browser tests from
    the Go suite pass.
  - Size and speed, measured against the same apps in
    `packages/benchmark/fixtures` (`next`, `astro`): JS shipped per page
    (gzip), and build time. Krate output must be smaller than the React
    (Next) and Astro builds of the same pages, and no larger than the Go
    compiler's output.

### Stage 7: Static Build Pipeline, Images & Precompression
- **Crates:** `krate-build`.
- **Go reference:** `internal/build/build.go`, `image.go`, `precompress.go`,
  `icon.go`, `sitemap.go`, `search.go`, `feeds.go`.
- **Dependencies:** `rayon`, `image`, `fast_image_resize`, `webp`, `brotli`,
  `flate2` (`zlib-rs`), `sha2`, `blake3`.
- **Scope:**
  - `rayon`-parallel page compilation with per-page arena drop.
  - `<Image>` SIMD resizing + WebP/AVIF/JPEG/PNG variants + blur placeholders.
  - Content-addressed `.br`/`.gz` precompression (immune to coarse mtimes).
  - Sitemap, RSS/Atom feeds, search index, `public/` sync, Iconify cache,
    `krate-env.d.ts` / `krate-content.d.ts` generation.
- **Exit gate:** `krate-rs build examples` and `krate-rs build packages/web`
  succeed; output matches Go `krate` on `fixtures/krate`.

### Stage 8: Content Collections, Markdown & Narrow Disk Cache
- **Crates:** `krate-build`.
- **Go reference:** `internal/markdown`, `internal/build/diskcache.go`,
  `page_content.go`, `contenttypes.go`.
- **Dependencies:** `pulldown-cmark`, `syntect` or `tree-sitter-highlight`,
  `serde_yaml` / frontmatter parser.
- **Scope:**
  - GFM Markdown + MDX + frontmatter schema validation + accessible task-list
    checkbox labels + local Markdown image tracking.
  - Content-addressed disk cache with parsed-input digests, narrow per-page
    collection dependency keys, nonblocking writer lock, and safe GC of retired
    entries.
- **Exit gate:** `pnpm test:standalone <go-krate> <krate-rs>` passes **12/12**
  stages AND `pnpm test:collections <krate-rs>` passes **13/13** stages.

### Stage 9: Production Server, SSR / ISR / Streaming / PPR & API Sidecars
- **Crates:** `krate-build` (`serve`).
- **Go reference:** `internal/build/serve.go`, `ssr.go`, `api.go`,
  `revalidate_host.go`, `middleware.go`.
- **Dependencies:** `tokio`, `hyper` / `axum`.
- **Scope:**
  - Production HTTP server with precompressed `.br`/`.gz` negotiation, security
    headers, redirects, middleware, and clean shutdown.
  - Node/Bun/Deno SSR & API sidecar supervision (ephemeral-safe port picking,
    authenticated internal endpoints, ISR/PPR/streaming, route invalidation).
- **Exit gate:** Full Playwright browser conformance (Chromium, Firefox,
  WebKit) + `packages/benchmark/fixtures/krate-ssr-tsx` + all 5 OSS apps build
  and serve cleanly.

### Stage 10: Dev Server, Watcher & HMR / SSE Reload
- **Crates:** `krate-build` (`dev`).
- **Go reference:** `internal/build/dev.go`, `dev_startup.go`, `devcontent.go`.
- **Dependencies:** `notify`.
- **Scope:**
  - Debounced file watching, startup fingerprint reconciliation, overflow
    recovery (including Windows NTFS coarse-mtime directory enumeration),
    `Server-Timing` revision resume over SSE, error overlay, and targeted
    invalidation of affected pages + SSR module graphs.
- **Exit gate:** Delayed-subscription browser reload test + repeated-save
  freshness probe pass on Linux, macOS, and Windows.

### Stage 11: Plugins (JS + WASM), Quality Checks, Deploy & Media
- **Crates:** `krate-build`.
- **Go reference:** `internal/plugin`, `internal/check`, `internal/deploy`,
  `internal/ogimage`, `internal/scene3d`.
- **Dependencies:** `rquickjs`, `wasmtime` (or `wasmi`).
- **Scope:**
  - JS plugin lifecycle hooks via `rquickjs` + optional WASM plugin host.
  - `krate check` / `krate fix` (SEO, accessibility, duplicate title/description
    warnings, broken links, budgets).
  - Deploy adapters (Cloudflare, Vercel, Netlify, Node standalone, Docker),
    `ogimage`, `scene3d`.
- **Exit gate:** `krate-rs check` matches Go `krate check` diagnostics on
  `examples/`, `packages/web`, and `standalone-control.mjs`.

### Stage 12: Developer Tooling (`migrate`, `jsxedit`, `mcp`, `inspect`, `doctor`)
- **Crates:** `krate-tools`, `krate-cli`.
- **Go reference:** `internal/migrate`, `internal/jsxedit`, `internal/mcp`.
- **Scope:**
  - `krate migrate` codemods rewritten on `oxc_parser` + `oxc_traverse`
    (Next.js App/Pages Router, Vite, Google Font self-hosting, `next/*` shims).
  - Structural `jsx_edit` (with `includeSources` dry-run preview, import
    conflict guards, CRLF preservation).
  - `krate mcp` server, `inspect`, `doctor`, `explain`, `info`, `clean`, `init`.
- **Exit gate:** Re-run migration suite on all 5 OSS apps + `jsx_edit` and MCP
  regression tests.

### Stage 13: Native Desktop Runtime (`krate-native`) & Cutover
- **Crates:** `krate-native`, `krate-cli`, `packages/core`, `scripts/`.
- **Go reference:** `packages/native/*`.
- **Dependencies:**
  - macOS: `objc2`, `objc2-app-kit`, `objc2-web-kit`
  - Linux: `gtk4`, `webkit6` (or `gtk` + `webkit2gtk`)
  - Windows: `windows`, `webview2-com`
- **Scope:**
  - Direct OS WebView + multi-view layout containers, custom URI scheme
    streaming + signal burst flushing (`WaitSignalFlush`), menus, clipboard,
    drag-and-drop, release/restore memory management, updater, crash reporting.
  - Cross-compile CI & release pipeline for all 6 targets (`linux/darwin/win32`
    x `x64/arm64`), flip `@krate/core` to ship the Rust `krate` binary, and
    retire `packages/compiler` + `packages/native` Go code once all CI gates
    and private-app/OSS benchmarks confirm speed and RSS wins.
- **Exit gate:** Full CI green across Ubuntu, macOS, Windows (native GUI +
  compiler + browser conformance + install smoke tests) and benchmark targets
  met (~1.8x–2.5x faster cold builds, ~45%–70% lower Peak RSS).
