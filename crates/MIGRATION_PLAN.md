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
   Go plugin gRPC/SDK (`pluginsdk`), and no `go:init`. This includes the native
   plugins of Krate Native, which are Go packages. Go API routes and the Go
   host code of native apps stay, as processes of their own. JS
   plugins run via `rquickjs`, and native compiled plugins target WASM
   (`wasmtime` or `wasmi`).
6. **Parity means meaning, not bytes:** Rust output does not have to match
   Go's byte for byte. Hashes, code splitting, chunk layout and file names
   may differ.
   - The rule: output is the same size or smaller, keeps every behaviour
     and the same form (rendered DOM, hydration and interactions, URLs and
     routes, site file contents), and builds faster.
   - Differential checks compare decoded content, DOM equivalence, browser
     behaviour, exit codes and diagnostics.
   - A difference is a defect only when the Rust output is larger or slower,
     or loses functionality or form.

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
- **Exit gate (met):** `cargo test -p krate-frontend --test it conformance::` passes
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
  - IR snapshots (`crates/krate-ir/tests/it/snapshots`) for state, signals,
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

- **Wave 3C (2026-12-19, branch `t3/rust-server-feature-parity`):**
  diagnostics and CSS-signal errors, compared with Go's binary on small
  fixtures and on examples/ and packages/web (debug builds, no gates).
  - CSS signals: a rendered component whose `createCSS*` state cannot
    compile fails the build with Go's text (`createCSS* in Name:line:
    reason. Replace it with createSignal ...`), as do a handler on a CSS
    trigger (it would be dropped) and a scope part with no scope above it
    (createScope's default reports it). Errors are reported for rendered
    instances only, as in Go. The lowering now covers what Go's annotator
    registers: arrows bound to variables (through memo/forwardRef),
    default exports, fragment roots and early returns. Generated imports
    go at the end of the module and rewrites keep line breaks, so
    positions match the source.
  - krate-ir gains `PageIr.diagnostics` (render-time diagnostics the
    build reports), `InstanceSummary.module`, and a module and a
    `client` flag on `Unsupported` and `Declined`.
  - Build lints with Go's text, hints and positions: KR5001, KR5002,
    KR5004 to KR5007 (event and form props), KR2001 and KR2003 to KR2006
    (hook dependencies), KR8032 (content prop with children, error),
    KR8361 (empty boolean attribute), KR7123 (Sass, Less, Stylus import,
    error).
  - `PageIr.unsupported` and `PageIr.declined` are reported as warnings
    when nothing renders the region again (KR8320, KR8321, KR4007,
    KR8011, KR8352); examples/ and packages/web report nothing new.
  - Codes: invalid generated client code is no longer KR5004 (uncoded,
    Go's code generator hint); the outDir guard uses Go's KR8350 instead
    of the unregistered KR8021.
  - Coverage: of 160 codes Go emits outside native code, 116 had no
    emitter in krate-rs; 102 remain, of which 20 are native or scriptc
    build paths and 10 are class/HOC lowering codes that do not apply to
    krate-eval. The list with status is in the wave's scratch
    `cov/COVERAGE.md`.
- **Remaining (Wave 3C):** rendered-component lints (KR4008, KR6002,
  KR6003, KR7003, KR7105, KR8302, KR8322, KR8323, KR8330, KR8331,
  KR8351, KR8354, KR8356, KR8357, KR8820, KR3010), React source lints
  (KR4001 to KR4006, KR7002, KR7006, KR7126, KR7127, KR8031, KR8301,
  KR8362), and build-stage codes for actions, server components,
  routes, metadata and output. KR8018 to KR8020 are Rust-only codes
  missing from the registry. Go's handle-as-prop scope parts
  (`props.scope.trigger()`) are not lowered by scope_parts.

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
    reads of reactive bindings become getter calls, property reads on a
    resource stay reads wherever it went (`client/live.rs` follows it through
    aliases, functions and imports), destructured props stay
    live reads of the props object, custom hooks take getter arguments and
    return derived values. What an import is depends on the file it
    resolves to and where the hook is defined (`ClientCompiler::compiles`,
    `client/hook_exports.rs`), never on the text of the specifier. Class components run on the runtime's class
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
    30 bits as React does. Each server id carries a hook site derived from
    its module filename, enclosing bindings and local ordinal. Hydration
    consumes each site's ids independently. Later mounts get client ids.
  - Gates: krate-ir's React differential 137/137 (20 new fixtures in
    `crates/krate-ir/tests/fixtures/reactdiff`: class state, fields,
    defaultProps, getDerivedStateFromProps, contextType, nesting with
    function components, PureComponent, boundaries, componentWillMount, a
    class page; lazy resolved, in Suspense, imported, class and errors;
    useId in several components, nesting, lists, deep trees, Suspense).
    The no-JS check now matches all 29 pages. Chromium matches 188
    of 194 including the review fixtures. React hydrates its own HTML
    for the useId oracle. The adoption probes include a Suspense
    input whose node identity and user-entered value must survive.
  - Review regressions in `krate-renderer/tests/fixtures/review` cover
    dynamic dispatch, render snapshots, keyed callbacks, changing spreads,
    URL actions, generated names, Suspense owners, display and layout
    effects, lazy rejection and component aliases. The IR also rejects
    event strings on custom elements. Immediate content skips fallback
    lowering. Partial pages retain ids for successfully rendered sites.
- **Not yet done:**
  - Cross-module evaluation: done in Stage 6 (`r18/class_derived_state`
    matches). A lazy `import()` renders the
    fallback as React's static renderers do; rendering the module, as a
    streaming renderer would, needs the bundler and a client Suspense that
    keeps server content while the module loads.
  - Repeated instances of one hook site still consume ids in render
    order. Skipping one instance can shift that site's later ids. Modules
    with identical filenames and binding paths can also share a site.
  - Islands: a page hydrates as one root; per-island hydration (boundary
    markers are written) needs the bundler stage.
  - The old gate (`packages/benchmark/fixtures/krate`) needs multi-module
    bundling and moved to Stage 6.

- **Output fixes (2026-12-22):** the rules that were wrong, each with
  browser tests in `krate-build/tests/it/client_state.rs` (Chromium,
  Firefox, WebKit) unless named otherwise.
  - A call that creates state (`createSignal`, project functions built on
    it, `client/state.rs`) runs once per mount, whatever its arguments read.
  - A hook call inside an expression is lifted into a declaration
    (`client/hook_values.rs`, `krate-bundler/tests/it/hook_values_browser.rs`).
  - `children` is absent when there are none and the value itself when there
    is one, in the browser and per request; a test of changing children
    tests what they render.
  - Patterns read any key, nested defaults and rests (`PathSeg`).
  - `<X.Provider>`, `<X.Consumer>` and `X.use()` belong to a context by what
    X is. A module exports its contexts as `<Name>` among the reactive names.
  - krate-eval trusts an object constant when nothing writes to it before
    the first render ends. Handlers, refs, effects and timers run later, and
    a write to an object its writer has just made, or a part given to a
    component, changes nothing else (`interp/lazy.rs`).
  - `PageIr::left_out` lists content with no value at build time that waits
    for the browser; the build reports it (KR8011).
    `left_out_attrs` is the same for attributes. What a loading resource
    leaves out is in neither.
  - Numbers formatted for `en-US` have a value (`krate-eval/src/builtins/
    intl.rs`), compared with Node's in `tests/it/number_format.rs`.
  - `?raw` and `?url` imports are modules of their own (the file's path with
    the query, `resolve::data_query`), constants in pages, islands, Node
    bundles and dev; JSON has its keys as named exports
    (`krate-bundler/tests/it/assets.rs`).
  - A page or layout that exports the component of another module is read as
    one that renders it (`krate-bundler/src/entry_exports.rs`), so an island,
    an async component or a class keeps its tier
    (`krate-build/tests/it/entries.rs`). TSX cannot stand in a `.ts` file:
    such a page is a warning of the route scan (`krate-build/src/routes.rs`).
  - Icons in browser code (`krate-bundler/src/client_icons.rs`): a name
    written on `<Icon>` compiles to a marker that the bundler replaces with
    the picture, so it is tree-shaken with its component. A computed name
    uses another helper, `iconNamed`, whose table has what the modules the
    page's entries reach can name.
  - `K.createSignal` of `import * as K from '@krate/runtime'` is read as a
    named import (`krate-bundler/src/namespaces.rs`).
  - Server code in the browser bundle: a module that reads private variables
    or leads to a Node built-in has no side effects there, so a barrel that
    names it does not ship it (`rolldown_backend.rs`, `ServerCode`; a second
    pass runs only for a site that has such code). A built-in the bundle
    still uses is KR8009 at the project's import. A page rendered per request
    that does nothing in the browser itself and reaches server code is a
    server component.
  - Ids and class names are made of paths from the project's directory
    (`TierAnalyzer::stable_path`), so a copy elsewhere gives the same files.
  - KR8310 is about reads that are in the browser's code or that the static
    render ran, not about the modules a page can reach. Static HTML has such
    a read as undefined, as the browser does.

### Stage 6: Bundler Boundary (Islands, Chunks & SSR Bundles) (In progress)
- **Crates:** `krate-bundler` (and changes in `krate-eval`, `krate-ir`,
  `krate-renderer`; `krate-build` and `krate-rs build` call it until
  Stage 7).
- **Go reference (behaviour only):** `internal/bundler`,
  `internal/build/serverbundle*.go`, `clientboundary.go`, `islandcss.go`,
  `islandgraph.go`, `packageboundary.go`.
- **Decision: Rolldown, behind `Bundler`.** `rolldown` 1.5.1 depends on
  the same oxc release as the workspace (0.163: one copy of every oxc
  crate, no duplicates), adds about 100 crates and 80 s to a cold debug
  build of the crate, and its Rust API is small (options, one plugin
  trait, `generate()`). It brings what a focused oxc bundler would have
  to rebuild: ESM/CommonJS interop for npm packages (React, Radix, zod),
  scope hoisting, code splitting, tree shaking across packages,
  `oxc_minifier`, content hashes and a module graph with module ids per
  chunk. Its output is deterministic. It is async and uses rayon itself,
  so a build runs on its own thread with a current-thread tokio runtime,
  never on a rayon worker (no pool deadlock). The pipeline only sees
  `krate_bundler::Bundler` (`BundleRequest`: entries, virtual modules, a
  source transform, aliases, import contexts, defines, externals;
  `BundleOutput`: content-hashed files with their imports and source
  modules), so the backend can be swapped. API stability is the cost:
  Rolldown is pinned (`=1.5.1`) and upgraded with oxc.
- **Cross-module compilation:**
  - `krate-eval` evaluates a page's modules in one realm: closures,
    scopes and JSX values remember their module and run there; import
    bindings read the exports of linked modules (named, default,
    namespace objects, re-exports, `export *`), resolved lazily and
    cached per realm. Recursive star resolution compares canonical bindings,
    omits ambiguous namespace entries and rejects ambiguous named imports.
    Defaults and namespaces preserve identity. Reads of cyclic bindings
    and unlinked imports conservatively decline.
    Browser-only globals are absent at build time, as on the server
    (`typeof window` is "undefined", reading it throws).
  - `krate-ir`: `ModuleSet` loads the modules a page reaches through a
    `SourceLoader` (the loader decides what is a module: project sources,
    and CSS modules as their class maps) and `compile_page_in` lowers
    them in that realm. Imported components are lowered in their own
    module, imported helpers and constants fold, contexts keep their
    identity across modules. `External` nodes remain for packages and
    island modules, with their module path and the caller's bindings
    they read. `function Layout(children)` gets the page as its argument.
  - Instantiation precedes initialization in dependency source order.
    Top-level declarations still evaluate on demand. A linked consumer
    that may mutate or leak an object prevents folding it. Arbitrary
    top-level effects are not replayed. See `krate-ir/tests/cross_module.rs`.
    Lazy `import()` targets are compiled and split into their own chunks; the server HTML
    keeps React's static behaviour (the Suspense fallback).
- **Runtime tiers** (`tiers.rs`): packages from their package.json
  (a dependency on a reconciler library or a `react.islands` listing:
  React; on react or react-dom, or code that imports React: Preact;
  otherwise plain JavaScript bundled with the page); local modules from
  what they import (a React-tier import makes the module React; a
  Preact-tier import, or a hook of a local Preact module, makes it
  Preact; the components of an island module become islands where they
  are used). Pages and layouts always run on Krate. A page with no
  island loads only the trimmed Krate runtime. Package metadata is cached
  independently of React reachability from each compiled subpath. Local
  tiers converge within each strongly connected component before caching.
- **Islands** (`islands.rs`): an outermost JSX element whose tag (or a
  tag inside it) is from an island tier is moved into an island module
  of its own; the page keeps `__krateIsland(id, tier, getter)`. The
  root's ordinary attributes are evaluated by the page in the getter (signal
  reads re-render the island, functions pass by reference); other
  bindings the subtree reads are captured. With JSX-valued attributes or
  keys the whole attribute sequence stays together in the island to preserve
  spread precedence and call order. The rewritten page's semantic references
  determine which import specifiers remain. Hosts are
  `<krate-island data-island>` elements (display: contents) that the
  client adopts in place. Preact islands with build-time props are
  server-rendered once per build in Node (vendored
  preact-render-to-string) and hydrated; real React islands likewise
  with react-dom/server and `hydrateRoot` (`react_ssr.rs`), except
  reconciler canvases, browser-only props and islands that throw, which
  keep their `client:fallback` text and a reason. Both tiers are one
  bundle with import contexts: `react` is Preact's compat layer by
  default and real React in the `react` context, and only modules that
  reach React get a copy per context, so a library both use (zod) is
  one shared, tree-shaken chunk. One island entry per page and tier;
  the React chunk is shared across pages. A reconciler pulled into a
  Preact island fails the build (KR8009, naming `react.islands`).
- **Client bundle** (`client.rs`, `app.rs`): one Rolldown build of every
  page's hydration entry. Project and workspace sources go through the
  Krate client compiler (cached per module, compiled with the pages on
  rayon); `krate:runtime` is a facade re-exporting exactly the runtime
  names the modules use from the runtime's ES modules, and the client
  helpers are trimmed to the same names; names imported from
  `@krate/runtime` that the trimmed runtime has go through the facade.
  Shared chunks, minification, `assets/<name>-<hash>.js`. Imported
  assets get `/assets/<name>-<hash>.<ext>` (content hash, the same in
  the HTML and every bundle); stylesheets (CSS modules scoped by
  krate-css) are collected per page from its chunks and its islands'
  chunks and written as one hashed stylesheet. Pages are written with
  module preloads of their static imports: six in the head, the others in
  a template whose links js/boot.js adds after the first paint. Fonts of
  the page's stylesheets are preloaded (`fonts.rs`). Async pages (server
  components) ship no hydration entry.
- **Server bundles** (`server.rs`): `.krate/server-bundles/<page>.server.mjs`
  for request-time pages (a render mode other than SSG, or an async
  page): the page and its project imports for Node, JSX on the server
  runtime, `react` on `@krate/runtime/react-server`, CSS modules as class
  maps, packages external, the runtime bundled in. Each exports the page
  and `render(props)`, with `<page>.watch.json` (source files) and
  `<page>.css.json` (CSS module maps).
- **Concurrency:** pages compile on rayon with per-page arenas; shared
  caches (tier analysis, compiled modules, stylesheets) are `Send + Sync`;
  results are collected in route order. Output is byte-identical on 1,
  2, 4 and 8 threads, content hashes included (`tests/app.rs`). Fresh output
  directories cover cyclic imports, competing subpaths, both React contexts
  and server-rendered Preact markup.
- **Gate status:**
  - Island and SSR bundle smoke tests: met (`tests/tiers.rs`,
    `tests/server.rs`: server bundles load and render in Node).
  - Benchmark fixture: met. `tests/benchmark.rs` builds a copy of
    `packages/benchmark/fixtures/krate`: DOM-equivalent to React's render
    and, with `KRATE_GO_BIN`, to the Go build of the same fixture;
    hydrates in Chromium (the counter counts).
  - Tier selection: met for the Go suite's real-React and zod tests
    (`tests/tiers.rs`, Chromium with `KRATE_BROWSER`): a source page loads
    no Preact or React; a compiled React package is a Preact island,
    server-rendered, hydrated, with a signal prop bridged; a reconciler
    library is a real React island (a signal recolors the canvas), the
    React chunk is shared by the pages that use it and not loaded by the
    others; `react.islands`; KR8009; zod tree shaken (no locales, under
    40 kB gzipped) and one chunk shared by both kinds of island, both
    validating in the browser.
  - Size and speed: met. Median of 5 builds of the benchmark page
    (release `krate-rs`, 2026-12-17), gzip -9 of the JavaScript the page
    loads:

    | Build | JS (gzip) | Build time |
    |-------|-----------|------------|
    | Krate (Rust) | 12.94 kB | 0.071 s |
    | Krate (Go) | 22.1 kB (11.4 kB runtime and page, 10.7 kB router) | 0.27 s |
    | Next 16.5 | 175.9 kB | 6.96 s |
    | Astro 5 + React | 47.4 kB | 3.73 s |

    All five Rust runs produced byte-identical files. The benchmark
    changed from 14,044 to 12,940 gzip bytes and the counter from 11,614
    to 12,886. These measurements include the earlier 1,157-byte SPA
    router and predate the history and focus changes.
    Static unkeyed maps use native map
    without the keyed list runtime. Imported arrays use a list refreshed
    on render because their contents can change in place. The other three
    rows are the earlier comparison measurements. The benchmark test also checks the rendered
    list and drives the counter in Chromium.
  - Examples in Chromium: all 37 built routes hydrate without page
    errors and `examples_divergences.json` lists none (the probe compares
    issue signatures and the scripted demos; it does not drive every
    interaction, see the Stage 10 fix round). The branch and key demos
    assert the exact log rows appended by mount effects. The gate compares
    all built and probed routes and ordered issue signatures. It checks
    generated ID references and allows missing /hero.png on / and
    /api/hello on /edge-cases/ only. Three of 40 are excluded: blog-index
    needs content collections, and go-component and server-runtime-demo
    import removed Go components.
  - Workspace tests, clippy with warnings denied, fmt, lint and 1/2/4/8
    thread determinism pass. Node differential has 17,208 exact, 3,620
    declined and zero mismatches of 20,828. IR React differential passes
    137/137 and the no-JS check passes 29/29.
  - Chromium differential: 192/198 including the review fixtures, four
    exact P2 differences and two server cases. Every fixture with server
    markup (186) keeps its elements during adoption.
    The useId oracle hydrates React server HTML, checks label references
    and verifies later client mounts. The browser runner rejects unrelated
    failures even on listed cases.
  - All 17 tier tests pass in Chromium. A browser or mandatory E2E run
    fails on missing prerequisites. Idle and visible directives
    defer loading and cancel pending work on disposal. Eager chunks are
    preloaded. Preact SSR accepts spreads resolved by the IR. Direct
    package hook calls in a page produce a diagnostic. The router retains
    matching layout island hosts and state through navigation and back.
    A delayed response cannot overwrite a later history destination.
    Scroll positions are per entry, pushes target the fragment or top,
    and focus moves to the main landmark or heading when needed.
  - CSS signal controls and panels, conditional visibility, intrinsic
    component aliases and public instance field and method decorators
    are exercised in examples. Decorator coverage is limited to the
    example forms. Server evaluation of decorated initializers is incomplete.
- **Wave 1B session 3 (2026-12-18), branch t3/rust-runtime-router-codegen
  (rebased on 40b81959; narrow checks only, gates after merge):**
  - `createCSSStack` in spread form (`stack.trigger/panel/close/current`)
    renders zero-JS radios and labels, with `pop()` resolved from the
    enclosing panel. Go builds this form into labels without radios. Test:
    `hydration.rs css_stack_spread_form_works_without_javascript`
    (Chromium, JS off and on).
  - CSS signal scope classes are numbered app-wide after the parallel
    compile (`krc0`, `krc1`, as in Go) and renamed in the client code, HTML
    and stylesheets (`scope_names.rs`). Dev keeps the module-hash names.
  - Lean runtime (`lean_runtime.rs`, Rust only, runtime package unchanged).
    A bundle whose code uses no refs, form controls or signal persistence
    replaces `refs.js`, the form half of `events.js` and `storage.js` with
    throwing stand-ins. The bundle is rebuilt if a module seen only in the
    output uses one. Counter page: 23.7 to 19.8 kB gzipped.
  - In Preact islands, `@krate/runtime` gets value router hooks
    (`navigation-react.js`) and Preact `Link`, `Head` and `Image` (Go's
    boundary shim), in the browser and in the island SSR. The SSR also sets
    `__KRATE_PRERENDER__`.
  - Go island browser tests are ported in `tests/island_browser.rs`:
    markers (fragment and text roots), a cycle and a dynamic import shared
    across both island kinds, pathname, and Link.
- **Wave 2C (2026-12-19), branch t3/rust-runtime-router-codegen (narrow
  checks per item, Chromium; gates after merge):**
  - A Krate island's server children stay server code: they render into
    a `<krate-children>` slot in its host (build time, and per request
    through the server runtime) and the island places that one node where
    its children go (`islands.js` `slot`). Hide and show move it, so
    islands in it keep their state; async components and components of
    the page module in the children build, as in Go. Krate islands on
    request-time pages are server-rendered per request. Tests:
    `island_browser.rs` (the nested-island test, un-ignored, with Go's
    fixture), `async_islands.rs`, `krate-serve/tests/islands.rs`.
  - Go island browser tests ported: image constructor (`<Image>` aliased
    beside `new Image()`, Go's tagImports), keyed islands across
    `router.refresh()`, kept provider slots that change shape, island swaps
    (`krate-serve/tests/islands.rs`, fixtures under `tests/fixtures`). They
    exposed and fixed: the SPA router registers as the runtime's live
    router (refresh, push, replace, state; `boot.js` stands in until it
    loads; an action that revalidated refreshes), server-component hosts
    carry their key (`data-key`), a swap morphs the page so kept islands,
    their focus and their slots stay (their new server children and props
    arrive), same-origin redirects are followed, router hooks are read
    through getters in Krate code (Go's routerHooks) and real-React
    islands get the value hooks, async components in client-reached
    modules compile, and an async page that reads cookies(), headers() or
    searchParams while prerendering renders per request (`ssr` in the
    manifest), as Go's prerender does.
  - Not ported: in-place mount and layout provider context. Both need
    Preact and real-React islands that take server children (Go's
    preactSlotJS, clientboundary.go and islandcontext.go: the provider's
    children arrive as HTML slots, nested islands mount under the
    provider's context). The Rust build refuses those fixtures with KR8018
    (a JSX child is a function crossing into a client island).
  - Inline actions: Preact island action forms (Go's preactActionFormsJS,
    `js/preact-action-forms.js`, browser and SSR) and KR7001 for a
    capturing inline action in a module an island bundles.
  - Lean runtime: decided from the parsed module (oxc): property keys, JSX
    attribute and member names, identifiers and imports, never comments or
    strings; element and signal calls whose props or options are not a
    literal keep refs, controls or persistence; code that does not parse
    keeps everything. examples and packages/web build byte-identical JS to
    the word scan; a Chromium crawl of all 196 pages hits no stand-in.
  - The bundle cache key includes `single_file`.
- **Wave 3B (2026-12-19, branch t3/rust-real-site-parity-sweep; narrow
  checks only, gates after merge):** HTML structure, portals, `@renderer`,
  dev markers and a hydration review, from the Go vs Rust IR comparison.
  - `@renderer` children (Go `irtree/renderer_children.go`): the call-site
    children of a renderer component (decorator or `"use renderer"`,
    declared here or imported, packages included) compile to
    `children: sceneChildren(() => [...])` and never render to HTML. Scene
    elements thunk their function props (events stay functions), a plain
    variable ref becomes a callback, and while a renderer's `h` is
    installed the prelude's regions, lists, component elements, providers
    and Suspense return the renderer's forms (a function, `krateList`,
    `h(Comp)`, the provider element, `krate-suspense`). Providers around
    the call site ride on the thunk as `__kctx`. A Suspense inside renderer
    children no longer makes the page stream. Test: `renderer.rs` on Go's
    renderer_vendor fixture (linked and installed), the scene evaluated in
    happy-dom. Difference: Go compiles a renderer copy of each component a
    scene reaches; Rust compiles a component once, so its function props
    stay functions and its reactive props are getters (konva reads getters;
    three reads thunks, so a reactive prop passed through a user component
    inside a three scene is read once).
  - Portals (Go `irtree/portal.go`): `createPortal` in a child position is
    a `Node::Portal`, written as `<template data-krate-portal=ID
    data-krate-portal-target=SEL>content</template>` (Go's selector rules);
    the client's `portal()` adopts the template and moves its nodes into
    the container. `<Portal>` and containers other than literals still
    mount through the client (no `kratePortalTarget` registration).
  - Markup errors (Go `htmlemit.go` CheckElementMarkup and SSREval): an
    invalid element or attribute name, children of a void element and a
    plain object rendered as a child are build errors with Go's wording in
    `PageIr.diagnostics` (Go uses no KR code for them), instead of silent
    drops. Test: `krate-ir/tests/markup_errors.rs`.
  - Dev inspector (Go `renderer/devmarks.go`, `build/devcomponents.go`):
    dev builds (`AppConfig::dev_inspect`, set by the dev session only)
    write `data-kd` markers, `kd:` comments for runtime components and the
    `__krate_dev_components` table; dev page-cache records are salted.
    Production writes none. Test: `krate-dev/tests/browser.rs
    component_inspector_in_chromium` (Alt+I draws outlines). Not done: the
    island and "use client" boundary rows, and the per-scope signal and
    hydration-time registrations Go's hydration JS adds.
  - Hydration review: the client compiler did not know the global
    `<Show>` and `<For>` (ReferenceError on hydration); they now compile to
    the conditional and list krate-ir renders. `hydration_drift.rs` builds
    fixtures for conditional siblings, keyed reorder/insert/remove, nested
    lists, text splitting, fragments and fragment rows, Show/For,
    null/undefined/boolean children, components and portals, hydrates them
    in happy-dom and fails if hydration replaces a server element, changes
    the text or errors, or if updates do not keep the nodes React keeps.
  - Seen, not from 3B: `app.rs
    a_counter_ships_the_runtime_without_refs_forms_or_persistence` fails
    (a counter ships the forms piece) with or without these changes.
- **Remaining for Stage 6:**
  - In-place mount and layout provider context: done (Wave 2C-2). The
    server parts of a Preact or React island of a server component (JSX
    a server component hands it: children, JSX props, server components
    inside it) are slots: the island renders a placeholder, the page's
    renderer puts the slot's markup there (Preact: between
    `<!--krate-slot:ID-->` markers, adopted in place by
    `js/island-preact.js` as Go's preactSlotJS; React: a
    `<krate-children data-krate-slot>` the island renders with that
    markup). A slot carries the provider context in scope there (Go's
    islandcontext.go): createContext call sites are keyed by module and
    index in island and server bundles (`context_keys.rs`) and in Krate
    code (`context(default, site)`), so nested Preact islands mount under
    the slot's providers, React and Krate islands re-provide their own
    copy, and the server renders nested islands with the provider's
    value. Krate islands take server parts in attributes too. Ported:
    `krate-serve/tests/islands.rs` `islands_mount_their_server_children_in_place`
    (Go's in-place scenario without `/late/`) and
    `islands_see_the_context_of_a_layout_provider` (Chromium).
    Remaining: (a) `/late/` of the in-place scenario: a Krate component
    that throws a promise while it hydrates does not suspend (its hydration
    leaves an empty placeholder; Go's Preact island waits and keeps the
    server nodes); (b) a Krate island in a Preact provider's slot is
    rendered at build time by krate-ir without the provider's value (it
    renders in the browser instead); (c) Go's other server-part shapes
    (asChild trees, `__krateTree` client components in children) are not
    compared beyond these fixtures.
  - Async pages (server components): done (`server_islands.rs`,
    `tests/async_islands.rs`). Their modules and layouts are bundled for
    Node in server form; an island (a Preact or React tier tag, or a
    hydrating Krate component of another module) writes its host with its
    props, checked to be plain data (KR8018), as JSON in `data-krate-cap`.
    SSG async pages are prerendered in Node at build time; Preact islands
    are server-rendered, Krate islands rendered by krate-ir with their
    props (and the islands in their children), React islands by
    react-dom/server. The page's entry mounts the outermost hosts, honouring
    `client:idle`/`client:visible`. Chromium: adoption keeps the server
    nodes, interactions and awaited props (`</script>`, U+2028,
    `__proto__` keys) hold. Remaining: request-time and ISR async pages
    get their hosts from the server bundle but no island SSR (still open
    after Stage 9); their `<Head>` now comes from the awaited data (Stage
    9 merges request-time head content into the document); a Krate
    module that imports a Preact package is Preact (tier rules), so a
    nested island of a Krate island comes from its children, and signal
    props reach Krate children only; JSX props other than children cannot
    cross from a server component.
  - Done: real React islands with build-time props are server-rendered
    with react-dom/server and hydrated with `hydrateRoot` (one
    `identifierPrefix` per island root, so `useId` agrees). Reconciler
    renderers, browser-only props, islands that throw and unfinished
    Suspense boundaries stay client-only, with a reason in
    `AppOutput::client_only_islands` (`tests/react_ssr.rs`, Chromium:
    server nodes adopted, no mismatch, signal props, shared React chunk).
    React islands in request-time pages are rendered at build time, like
    Preact ones; the resource hints of client-only React islands are not
    collected (Go's realhints). React islands inside async pages are
    server-rendered the same way.
  - Preact and React props still unknown after IR evaluation need
    request-time rendering. Hosts use elements instead of the Go Preact
    comment markers.
  - Complete server evaluation of decorated values and verify initial text
    as well as interactions. General package code remains unevaluated.
- **Wave 3A (2026-12-19, branch `t3/rust-compiler-output-parity`):**
  build-time evaluation gaps found by comparing Go's irtree with krate-ir
  (debug builds, narrow checks only; gates after merge).
  - Class helpers: `clsx`, `twMerge`, `cn` and `cva` are native Rust
    ports of the runtime's rules (Go's classmerge.go and cva.go,
    `krate-ir/src/lower/host/class_merge.rs` and `class_helpers.rs`),
    replacing the QuickJS run of class-helpers.ts. They bind to imports
    from @krate/runtime, from the npm packages (clsx, tailwind-merge,
    class-variance-authority, never loaded) and to a project's own
    `cn`/`clsx`/`twMerge` imports (shadcn/ui's `lib/utils`), so a
    shadcn-style page has its classes in the static HTML (it had none).
    class-variance-authority's `cva` joins without merging, as the package
    does; the runtime's merges. A value the build does not know still
    leaves the attribute to the browser. Tests: `tests/class_helpers.rs`
    (all 191 shared vectors of `class-merge-vectors.json`, an npm and
    `lib/utils` project, both cva flavours). A shadcn fixture builds the
    same HTML as Go's binary.
  - Router hooks: `usePathname`, `useParams`, `useSearchParams`,
    `useSelectedLayoutSegment(s)`, `krateCurrentRoute` and `useRouter`
    read the page's route (`compile_page_routed`; the bundler passes the
    URL and a dynamic page's params), as Go's routehooks.go. A dynamic
    route's template and status pages have none, so what reads them is
    left to the browser. Test: `tests/runtime_apis.rs`.
  - Runtime APIs: `createResource` (loading, `unresolved`; the data is
    `undefined` as in the browser, and a declaration that throws on it is
    unknown instead of ending the render),
    `createReducer`, `createExternalStore` (server snapshot, else the
    snapshot), `createDeferredValue`, `createMemoDeps`,
    `createCallbackDeps`, `createEffectEvent`, `createEffectDeps` and
    `untrack`. Test: `tests/runtime_apis.rs`.
  - A CSS-signal trigger keeps a class written as an expression (the
    Toggle component's label lost `krate-toggle`); test in
    `krate-bundler/src/signals.rs`.
  - Measured (same examples copy, Go reference rebuilt from it, 53 pages
    both build): `#root` DOM-equivalent 25 before, 27 after (30 and 32
    ignoring React's `value=""`/`class=""`); no element loses a class Go
    renders. IR smoke: 279 full, 80 partial before; 282 full, 77 partial
    after (Stage 4 was 223/132). The remaining partial components are
    compiled alone by the smoke test: 35 read imported module data, 33 a
    CSS scope passed as a prop, 8 a prop. The remaining page differences
    are accepted (more content than Go, React's form attributes, useId
    ids, the redacted boundary message, Go's duplicated class tokens) or
    are HTML structure of CSS-signal scopes and Radix wrappers (Wave 3B).
- **Remaining after Wave 3A:**
  - The class helpers follow the runtime's rules, not tailwind-merge's
    full config: a project's `extendTailwindMerge` or a class the rules
    group differently can give different static HTML than the browser
    computes (the runtime sets the attribute when the page hydrates; a
    page that ships no script keeps the build's value). Go has the same
    limit.
  - A page rendered per request has no build-time route; its hooks are
    left to the server render.

### Stage 7: Static Build Pipeline, Images & Precompression (Complete)
- **Crates:** `krate-build` (and `krate-rs build` in `krate-cli`; hooks in
  `krate-bundler` and `krate-renderer`).
- **Go reference (behaviour only):** `internal/build` (build.go, htmlgen.go,
  headtags.go, segments.go, generatestaticparams.go, image.go,
  precompress.go, routetypes.go), `internal/imageproc`, `internal/icons`,
  `internal/plugin` (sitemap.go, robots.go, feed.go). The product contract
  kept from Go: URLs and the dist layout, status pages, head and SEO tags,
  the sitemap, robots.txt and feed formats, the image URL scheme
  (`/_krate/images/<hash>_q<quality>_<width>.<ext>`), the icon caches and
  `KRATE_ICON_CACHE_DIR`, `krate-env.d.ts` and `.krate/types/routes.d.ts`.
- **Design:**
  - `routes.rs`: file-based routing with the established conventions
    (index and home, nested index, route groups, `_layout`, `[id]`,
    `[...slug]`, `[[...slug]]`, 404/500/403/401 and their aliases written
    as `<dir>/<status>.html`; `_*`, loading, template, `@slot`, `api/`,
    endpoints, route handlers and metadata routes are not pages).
    Dynamic routes get one page per `generateStaticParams` entry, evaluated
    with the build-time evaluator (`krate_bundler::params`, through a
    wrapper module), and a fallback template rendered with
    `__KRATE_PARAM_<name>__` sentinels when other params are served
    (`dynamicParams`). A page with props is compiled through a wrapper
    that passes them. The pages of a dynamic route (listed and template)
    read their params from the URL in the browser, so identical entry
    modules share one entry chunk: a route with a thousand param sets costs
    one entry. A static route wins over a listed param of the same URL (a
    warning names it), a listed param over a template; two equally
    specific pages are an error. `fill_pattern` refuses segments that are
    not portable directory names (Windows-reserved characters, drive
    prefixes, device names, trailing dots and spaces).
  - `document.rs`: the `<Head>` content of a page and its layouts as tags
    with identities. The renderer splits hoisted metadata and `<Head>`
    content by owner (the page via `PageIr::page`, then each layout from
    the innermost out); within an owner the last tag of a kind wins,
    across owners the page's (Go: dedupeHead), wherever a layout puts its
    `<Head>`. Then the title template, the site title and icon fallbacks, the
    `head` config, canonical, OpenGraph, Twitter and theme-color tags a
    page does not set, `noindex` on status pages, `lang` and the html and
    body attributes, view transitions.
  - Built-in tags: `krate-renderer::html::Hooks` lets the build finish a
    built-in tag; `krate_bundler::PageHooks` (`Send + Sync`) is called on
    the page workers for `<Image>`/`<Icon>` markup and for the document.
    The client helpers adopt the build's `<picture>`/`<svg>` as they are
    (they are static), so hydration keeps them.
  - `images.rs`: `<picture>` with AVIF (opt in, `images.formats`) and WebP
    sources kept only when smaller than the fallback at every width, the
    original format as fallback (PNG for transparency and PNG/GIF sources,
    else JPEG), 1x/2x for a requested width or the breakpoints, aspect
    ratio and a 16 px box-blurred placeholder; EXIF orientation applied;
    vector, animated and allowed remote sources passed through. Each source
    is processed once per build (a per-source `OnceLock`) on an image pool
    of its own (at most 4 threads) entered from a plain thread, so a page
    worker waiting for it never runs another page job that could re-enter
    the lock. Decoding has limits (16384 px per side, 512 MiB) with the
    size in the message; the source is converted to RGBA once and shared,
    resizing borrows it, and each width is resized, encoded and dropped
    before the next (a 6000x4000 JPEG peaks at 554 MB RSS, was 1,227 MB).
    Variants are cached by the BLAKE3 hash of the source and the options
    in `.krate/cache/images`, so a rebuild decodes nothing; entries unused
    for five builds, or the least recently used above 2 GiB, are pruned.
    AVIF is the `avif` cargo feature (default on; the release binary is
    31.9 MB with it, 30.1 MB without).
  - `icons.rs`: project cache, `KRATE_ICON_CACHE_DIR`, then the Iconify API
    (retries with backoff and Retry-After, `KRATE_ICON_OFFLINE=1` to forbid
    it; redirects only to the API's host, 5 s per request, 15 s per icon,
    60 s per build; the OS certificate store, else Mozilla's roots); local
    `icons/<name>.svg`; once per build per icon. Markup is untrusted: it is
    parsed as XML (roxmltree, no DTD) and rebuilt from an allow-list of SVG
    shape, group, gradient, clipping, mask, filter and text elements and
    their geometry and presentation attributes; `href` only as `#id`,
    `url()` only as `url(#id)`, no CSS escapes, every value escaped. A
    corpus of review bypasses and mutation-XSS strings is checked against
    html5ever's parse (`tests/icon_sanitizer.rs`).
  - `precompress.rs`: `.br` (q8 scripts/styles, q6 else) and `.gz` (level 9,
    fixed header) for text over 1 KiB when smaller, cached by the BLAKE3 hash
    of the input and the encoder settings in `.krate/cache/precompress`;
    nothing reads mtimes.
  - `site.rs`: sitemap (git last-commit dates in one `git log -z`, `%cI`
    converted to the UTC day, else the build day or `SOURCE_DATE_EPOCH`), robots.txt, RSS/Atom/JSON feed
    renderers, route types and the `krate-env.d.ts` bridge.
  - Publication: everything (public/, pages, bundles, server bundles in
    `<out>/.krate/server-bundles`, variants, site files,
    `.krate/manifest.json`, siblings) is staged next to the output and
    swapped in only when the build succeeded (`krate_bundler::publish`).
    The output may not be, contain or sit inside the project root, its
    sources, pages or public directory. A previous output is replaced only
    when it carries `.krate/publish.json` (its file list, written by every
    build) or the older `.krate/manifest.json`, or is empty;
    `--replace-out-dir` allows another directory and keeps its dotfiles.
    Files no build wrote (`.git`, `CNAME`) are carried into the new
    generation. The swap is one exchange rename on Linux and macOS
    (rustix `renameat_with`); symlinked or mounted outputs and other OSes
    are updated in place (new files renamed over, then the files the
    previous list has and the new one lacks removed). A lock file beside
    the output serializes builds into it, and once it is held the staging
    directories of interrupted builds are swept (no signal handler).
    Any error-severity diagnostic fails the build and keeps the previous
    output; `--keep-going` publishes what built and still exits 1.
  - Base path: `basePath` (or the path of `site.url`) is carried in
    `AppConfig` and prefixes every generated URL: stylesheets, preloads,
    entries and `data-krate-page`, island entry imports, imported assets,
    `<Image>` src and srcset, stylesheet `url()` and head links naming a
    file of the site (Go: prefixCSSURLs, prefixHeadURLs). Pages carry the
    `__krate_cfg__` block for the runtime; the router and the params
    helper read below the base.
  - CLI: `krate-rs build [dir] --config --out-dir --mode --precompress
    --no-summary --keep-going --replace-out-dir`, exit 0 or 1, the route
    size table. `sourcemap: true` is reported as unsupported.
  - Concurrency: pages compile on rayon with per-page arenas; Rolldown runs
    on a pool of its own (`KRATE_BUNDLER_THREADS`, or
    `BuildOptions::bundler_threads`; one worker more than asked, as one
    hosts the async runtime: a one-thread pool used to hang); images on a
    pool of their own; Node island renders in their own process group and
    a temporary directory each; shared state (hooks, image and icon slots,
    caches) is `Send + Sync`; results are ordered by route; ravif is
    pinned to one thread because it derives its tile count from the pool
    size. A build holds the project's `.krate/build.lock` (its caches are
    pruned). Output is byte-identical across page pools of 1, 2 and 8
    threads combined with bundler pools of 1, 4 and 8.
- **Dependencies:** `rayon`, `image` (PNG, JPEG, GIF, WebP decoder, AVIF via
  `ravif`/rav1e without assembly), `fast_image_resize` (SIMD),
  `webp`/`libwebp-sys` (lossy WebP; C, built with the C compiler QuickJS
  already needs), `png`, `brotli`, `flate2` (`zlib-rs`), `blake3`,
  `ureq` with `rustls` on `ring` (ring builds with a plain C compiler on
  every platform; aws-lc-rs needs cmake and NASM on Windows),
  `rustls-native-certs`, `roxmltree` (icon markup), `rustix` (exchange
  rename, process groups; Unix only). Cost: a cold
  debug build of krate-build's new dependencies takes about 40 s (libwebp
  and rav1e are most of it), the release binary grows from 23.6 MB to
  31.8 MB. Codec crates are `opt-level = 3` in dev builds.
- **Gate status:**
  - Images: met (`tests/images.rs`: variant sizes and formats decoded per
    width (AVIF through its `ispe` box), the resize keeps the picture, the
    placeholder decodes to 16 px, density widths, PNG for alpha, a WebP set
    larger than the paletted PNG left out, a cache hit on rebuild, the same
    bytes on 1 and 4 threads; `tests/pipeline.rs`: srcset, sizes and the
    published variants of a page).
  - Precompression: met (`tests/precompress.rs`: every sibling decodes to
    its source, none for small or incompressible files, rebuilds with
    mtimes in the past and future encode nothing and write the same bytes,
    a stale sibling with a newer mtime is replaced; same output on 1 and 4
    threads).
  - Pipeline: `tests/pipeline.rs` (routes, params, template, status page,
    head, public, sitemap, route types, manifest, same bytes across page
    and bundler pools, a failed build keeps the previous output, outputs
    over the project refused, user files kept, static over listed routes
    and conflicts, errors fail the build, page heads win over layouts'
    in both placements and nested, every URL under a base path resolves,
    one entry per dynamic route, one build per project, sourcemap
    reported), `tests/hydration.rs` (Chromium: `<picture>` and `<svg>`
    survive hydration; under `/base` a page hydrates, a link navigates on
    the client, a listed dynamic page reads its params, no request
    fails), `tests/icons.rs` and `tests/icon_sanitizer.rs` (no network),
    publication, island SSR and asset-root unit tests in krate-bundler.
    Every finding of the Stage 7 review has a regression test; those that
    exercise behaviour the old code had were run against it and failed.
  - Benchmark fixture: met. Same route set, DOM-equivalent `#root`, same
    head tags as Go.
  - Examples (`cargo run -p krate-build --example compare -- <go> <rust>`,
    both built from copies without the JS demo plugin, plugins being Stage
    11; it exits 1 on a difference its `--allow` file does not list).
    - Gate: met. With the four pages that need Stage 8 or removed Go
      components excluded (blog-index and blog/[slug] read `krate/content`,
      go-component and server-runtime-demo import Go components),
      `krate-rs build` of a copy of examples exits 0 and publishes 40 pages
      (2026-12-17); with them it fails and names each (blog/[slug] at
      planning: its generateStaticParams reads a collection), and
      `--keep-going` publishes the other 40 and exits 1.
    - Routes: Rust builds 40, Go 55. Missing in Rust: 3 Markdown pages,
      the docs plugin's 7 pages and blog/hello-collections (Stage 8),
      blog-index (`krate/content`, Stage 8), go-component and
      server-runtime-demo (Go components, removed by design).
    - Heads: the same title, meta and canonical tags on all 40 pages.
    - Sitemap: the same URLs for the routes both build; robots.txt
      identical.
    - `#root` DOM: 15 of 40 equivalent (ignoring `aria-current`). The rest
      are Stage 6 rendering differences or Go specifics: the active-link
      `aria-current="page"` Go adds (6 pages), React's useId ids
      (component-keyboard), CSS module and CSS signal class hashes (blog,
      csssignals), React's controlled-input `value=""` and `class=""`
      (5 pages), `showIf` writing a hidden element (index), compound
      components and Go's display:contents wrappers (overlay-control,
      overlay-novalue, tabs-demo, zerojs-demo, shadcn-radix), cn/cva
      helpers (react-dashboard, react-demo), resources and Suspense text
      (resource-demo, resource-nested-demo), server action URLs
      (react-actions, Stage 9), the class fallback (react-class), the
      unhighlighted `<code class="chroma ...">` (components-demo, Stage 8),
      Go's `readonly` and duplicated class (edge-cases, ui-demo), and the
      initial state Go leaves out (native-context).
    - Images: the same variants (PNG 800x500 and 1600x1000; no WebP on
      either side, it is larger for this image), Rust's 26-41% smaller.
      Go also publishes its internal `.meta.json` record; Rust does not.
    - Other files only in Go: llms.txt and llms-full.txt (plugin, Stage
      11), demo-notice.txt and demo-stats.json (demo plugin), the docs
      search index, sidebar and pagefind files (Stage 8).
    - Not adopted from Go: the build id meta, the Preact importmap, the
      `__krate_route`/`__krate_page` JSON and `<!--kl:-->` layout markers
      of Go's router (the Rust router has its own protocol, Stage 6).
  - `packages/web`: moved to Stage 8. It is the docs site: 111 Markdown
    docs through the docs plugin and content collections. It also needs
    the `@renderer` decorator in @krate/three's sources (the bundler
    rejects it, a Stage 6 gap) and pins @krate/runtime 0.5.0-rc.21, older
    than the runtime protocol the Rust compiler emits.
  - Speed (release, median of 5 warm builds, 2026-12-17; caches as each
    tool keeps them):

    | Project | Krate (Rust) | Krate (Go) | Cold Rust | Cold Go |
    |---------|--------------|------------|-----------|---------|
    | examples | 1.30 s (40 pages) | 7.13 s (55 pages) | 1.62 s | 33.7 s |
    | benchmark fixture | 0.088 s | 0.246 s | 0.108 s | 0.283 s |

    In the warm Rust examples build the page stage (compile 0.47 s, island
    bundle and Node SSR 0.65 s, client bundle 0.20 s) is almost all of it;
    precompression from the cache takes 36 ms and the rest under 40 ms.
  - Gates after the review fixes (2026-12-17, this checkout): `cargo test
    --workspace` (397 passed, 0 failed), clippy with warnings denied, fmt
    and oxlint pass; Chromium: the renderer differential has 198 fixtures,
    192 match, 4 listed P2, 2 need a server, 0 failures; the examples
    browser test builds 37 pages and all 37 hydrate cleanly; all 17 tier
    tests and both krate-build hydration tests pass.
- **Follow-ups (not part of the gate):**
  - `<Link href>` is not prefixed with the base path on the server or in
    the client helpers (the runtime's `withBase` applies to its own
    router and actions); links written with the prefix work.
  - Source maps (`sourcemap: true` is reported, not emitted).
  - The Windows paths of publication (two renames with retries, then in
    place) and of the island render (`taskkill /T`) are not exercised on
    Windows yet. The image pool's re-entrancy stress test passes before
    and after the fix: the old deadlock is timing dependent.
  - The active-link state (`aria-current="page"`) on `<Link>`, kept in
    sync by the router after client navigation.
  - `<Image src={importedImage}>`: imported files are published as hashed
    assets, but not optimized (the hook sees only the asset URL).
  - Pages with nothing to hydrate still load their entry and the router
    (Go ships no script for them).
  - The render mode of pages that stream because they use `<Suspense>`
    (the manifest and route types say ssg).
  - The examples gate above: DOM equivalence on the pages listed, which
    mostly depends on the Stage 6 items.
  - An `<Icon>` mounted only in the browser renders nothing (its SVG is not
    in the bundle).

#### Rust vs Go benchmark (2026-12-17)

Release `krate-rs` and the Go `krate` built from the same HEAD (03feae91),
same inputs, one build at a time. Figures are medians of 5 runs (3 for 100
and 1000 pages), cold = `dist` and `.krate` removed before each run, warm =
caches kept. The raw JSON lived in the scratch directory and was deleted
with it; the tables below are the record.

Real projects (Rust / Go):

| Project | Pages | Cold s | Warm s | Peak MB cold / warm | Dist MB (no .br/.gz) | Files (no .br/.gz) | JS gz KB median / max |
|---|---|---|---|---|---|---|---|
| benchmark fixture | 1 | 0.148 / 0.313 | 0.129 / 0.276 | 27 / 64, 10 / 28 | 0.04 / 0.07 | 5 / 6 | 13.0 / 11.1 |
| examples (pruned) | 40 | 1.34 / 5.02 | 1.24 / 4.60 | 382 / 568, 111 / 507 | 1.22 / 1.19 | 149 / 125 | 33.3 / 51.5 (max 104.4 / 131.0) |

Scaling, static pages (Rust / Go):

| N | Cold s | Warm s | Peak MB cold / warm | Dist MB (no .br/.gz) | Files | JS gz KB per page |
|---|---|---|---|---|---|---|
| 1 | 0.163 / 0.327 | 0.155 / 0.288 | 32 / 63, 15 / 27 | 0.05 / 0.07 | 6 / 7 | 18.6 / 12.3 |
| 10 | 0.207 / 0.369 | 0.192 / 0.286 | 71 / 101, 22 / 30 | 0.09 / 0.09 | 34 / 25 | 18.9 / 12.3 |
| 100 | 0.382 / 0.632 | 0.337 / 0.385 | 228 / 186, 35 / 42 | 0.44 / 0.30 | 304 / 205 | 18.9 / 12.3 |
| 1000 | 2.01 / 2.21 | 1.97 / 1.20 | 380 / 396, 167 / 101 | 3.95 / 2.38 | 3004 / 2005 | 18.9 / 12.3 |

Scaling, one dynamic route with N params plus the home page (Rust / Go):

| N | Cold s | Warm s | Peak MB cold / warm | Dist MB (no .br/.gz) | Files | JS gz KB per page |
|---|---|---|---|---|---|---|
| 1 | 0.197 / 0.444 | 0.196 / 0.383 | 34 / 86, 16 / 46 | 0.06 / 0.07 | 10 / 9 | 19.2 / 12.3 |
| 10 | 0.225 / 0.565 | 0.202 / 0.417 | 45 / 120, 24 / 45 | 0.08 / 0.09 | 28 / 27 | 19.4 / 12.3 |
| 100 | 0.343 / 0.937 | 0.299 / 0.518 | 62 / 222, 26 / 56 | 0.32 / 0.32 | 208 / 207 | 19.4 / 12.3 |
| 1000 | 0.765 / 2.41 | 0.874 / 0.989 | 111 / 470, 56 / 112 | 2.67 / 2.59 | 2008 / 2007 | 19.4 / 12.3 |

Per page at N=1000 (Rust / Go): static cold 2.0 / 2.2 ms, warm 2.0 / 1.2 ms,
peak 0.38 / 0.40 MB; dynamic cold 0.77 / 2.4 ms, warm 0.87 / 0.99 ms, peak
0.11 / 0.47 MB. Memory and time grow about linearly from 100 to 1000 pages
on both sides (no super-linear cell); the 1 and 10 page rows are mostly
process start-up and Rolldown/esbuild set-up.

Observations:
- Rust is 1.1x to 3.7x faster cold (3.7x on the examples, about 2x on the
  fixture and small sites, only 1.1x on static-1000: 2.0 s vs 2.2 s). Warm,
  static-1000 is slower in Rust (1.97 s) than in Go (1.20 s). A warm Rust
  build saves little at large sizes (cold/warm 1.02 at 1000 static pages,
  0.88 at 1000 dynamic: noise with 3 runs), so its per-page work is not
  covered by the caches; Go's warm build is 1.8x faster than its cold one
  at 1000 static pages.
- The dynamic route is where the shared entry shows: 1000 pages cost
  0.77 s and 111 MB in Rust against 2.0 s and 380 MB for the same pages as
  1000 static files, and Go does not share (2.4 s, 470 MB).
- Rust ships more JS per page for the generated pages: 18.9 KB against
  12.3 KB gz (the page entry plus the router chunk; Go ships the runtime
  and one per-page script). On the fixture it is 13.0 against 11.1 KB, on
  the examples 33.3 against 51.5 KB median (Rust smaller there).
- Rust writes one stylesheet per static page (1000 files named
  `<page>-<hash>.css` with identical content for the generated site, hence
  3 files per page, 3.95 MB against 2.38 MB). Go writes one shared
  stylesheet and, for each page, a byte-identical copy of the page script.
  The dist is a little larger in Rust for static sites because of this.
- Peak memory on the real examples is 382 MB against 568 MB cold, and 111
  MB against 507 MB warm. Static 100 pages is the one cell where Rust
  peaks higher (228 against 186 MB).

Method:
- Machine: AMD EPYC-Rome, `nproc` 12, 31 GiB RAM (about 20 GB available at
  the start, other sessions running, swap nearly full).
- Versions: rustc 1.99.0, Go built with `GOTOOLCHAIN=go1.26.1` (host go
  1.27.2), node v24.22.2, hyperfine 2.0.0, `krate-rs` 0.6.0, Go `krate`
  vdev, both from 03feae91.
- Every build ran under `flock ~/wt/rust-browser.lock` in a cgroup with
  `MemoryMax=4G` and `MemorySwapMax=0`, one at a time; the release build of
  `krate-rs` used `CARGO_BUILD_JOBS=4` (peak 1.8 GB). The largest build
  peaked at 568 MB, so no cap was reached or raised.
- Both compilers ran `build --no-summary --precompress` (Go precompresses by
  default, Rust on request); sourcemaps off. Cold removes `dist` and
  `.krate` (neither tool has a cache outside the project; no icons are
  used). Timing: hyperfine, `--warmup 1`, `--runs 5` (3 at 100 and 1000).
- Peak memory is the `Memory peak` line of `systemd-run --user --wait
  --pipe`, which is the whole cgroup: node (island SSR), esbuild and Go
  helpers are counted, and so is page cache charged to the cgroup. One
  cold and one warm run per cell, so no spread. Cross-check, largest single
  process RSS: examples 420 MB (Rust) and 531 MB (Go), static-1000 334 and
  389 MB.
- JS per page: script `src`, preload/modulepreload, `data-krate-page` and
  inline scripts of each HTML file, followed through static imports, each
  unique file gzip -9, summed per page. Dist sizes count everything under
  `dist` (including `dist/.krate`); "no .br/.gz" leaves out the
  precompressed siblings.
- Inputs: the benchmark fixture without `src/api` (Go bundles API routes,
  Rust does not before Stage 9); examples copied to scratch without
  blog-index, blog/[slug], go-component, server-runtime-demo, the Markdown
  pages, `src/content`, `src/api`, `native-*`, both demo plugins and the
  docs, llms, demo and `content` config; `sourcemap` false. Both build the
  same 40 routes. The generated sites (1, 10, 100, 1000 static pages; 1, 10,
  100, 1000 params of one dynamic route) use one template: heading and
  text, a shared layout with CSS, an imported component, a `createSignal`
  counter, a `showIf` block, a keyed list of 20 literal items and a link to
  the next page. The route sets match on every cell; N=10 and the fixture
  contain the heading, `Count: 0`, the button, the list and the link in both
  outputs (grep). No browser was run.
- Skipped or exceeded: none. Every size was within the 4 GB cap and the
  memory estimate (linear from the previous two sizes) stayed far below it
  (static 1000: 1.8 GB for Rust and 1.0 GB for Go; measured 380 and
  396 MB).
- Deviation: two extra builds of the 1000-page static site (one per
  compiler, to count file types, about 400 MB each) ran without `flock` and
  without a cgroup cap. They ran alone, one after the other.
- Not covered: the Go API sidecar and server bundles (removed from the
  inputs), the docs plugin, Markdown and collections (Stage 8), the
  `package.json` install step, and runtime behaviour in a browser.

### Stage 8: Content Collections, Markdown & Narrow Disk Cache
- **Crates:** `krate-build`.
- **Go reference:** `internal/markdown`, `internal/build/diskcache.go`,
  `page_content.go`, `contenttypes.go`, `internal/syntaxhighlight`,
  `internal/plugin` (docs*.go, feed.go, llms.go).
- **Dependencies:** `pulldown-cmark`, `syntect` or `tree-sitter-highlight`,
  `serde_yaml` / frontmatter parser.
- **Scope:**
  - GFM Markdown + MDX + frontmatter schema validation + accessible task-list
    checkbox labels + local Markdown image tracking.
  - Content-addressed disk cache with parsed-input digests, narrow per-page
    collection dependency keys, nonblocking writer lock, and safe GC of retired
    entries.
  - Syntax highlighting, moved from Stage 7: one highlighter for Markdown
    code fences and `<SyntaxHighlight>`, with Go's chroma token classes and
    theme CSS (sites style them). Markdown is its main consumer and Go's
    parity corpus is written for it; until then `<SyntaxHighlight>` writes
    unhighlighted `<pre class="chroma"><code>`.
  - From Stage 7: Markdown pages in the pages directory, `krate/content`
    and `krate-content.d.ts`, generateStaticParams over collections, the
    feed plugin's items (docs frontmatter; the RSS, Atom and JSON renderers
    are in `krate_build::site`), and the docs plugin's search index and
    pagefind output.
- **Exit gate:** `pnpm test:standalone <go-krate> <krate-rs>` passes **12/12**
  stages AND `pnpm test:collections <krate-rs>` passes **13/13** stages, and
  `krate-rs build packages/web` succeeds (moved from Stage 7: it needs
  Markdown, the docs plugin and content collections).
- **Status (2026-12-17):** done apart from the standalone control.
  - **Collections control:** 13/13.
  - **`packages/web`:** builds in about 4 s (Go: 12.5 s), with the same 145
    routes. `llms.txt`, `llms-full.txt`, `sitemap.xml`, `robots.txt` and
    `feed.xml` are byte-identical. Pagefind indexes the same 119 pages.
    - DOM comparison: 91/145 pages are equivalent to Go's.
    - 42 more differ only in the table of contents. Go misses some
      headings; Rust's matches the Markdown.
    - The rest are renderer differences on demo pages.
  - **`examples/`:** all 51 built routes load in Chromium without page
    errors or failed requests (the `react-class` demo throws on purpose),
    including the Markdown, docs and collection pages. Correction
    (2026-12-18): this was reported as "hydrate cleanly", but the probe
    only loaded each page. It did not compare the DOM after hydration
    with the served HTML or drive the interactions. The bug hunt that
    did found 17 defects on these pages (see "Fix round" under Stage 10).
  - **1000 pages:** cold builds take 2.17-2.52 s (Go 1.72-1.85 s). Warm
    builds take 0.78-1.00 s (Go 0.81-0.89 s).
  - **Review:** the post-Stage 5 work (Stages 6-8, the hydration fixes and
    runtime changes) was reviewed in three areas, and all 32 findings are
    fixed with regression tests. The fixes include:
    - island keys and CSS `url()` assets on page and bundle cache hits;
    - publishing that keeps carried user files when a swap fails;
    - file modes 0644;
    - icon and missing-image cache inputs, and a cache object sweep;
    - `<noscript>`/`itemProp` metadata hoisting;
    - error boundaries retrying their children in the browser;
    - dynamic built-in tags after hydration;
    - evaluator callback aliasing.

    Warm-build tests (`crates/krate-build/tests/it/pipeline/warm.rs`) build
    twice into one cache.
  - **Gates at 1c02711a:**
    - 476 Rust tests pass (4 ignored corpus tests) with Chromium and
      `KRATE_REQUIRE_E2E=1`;
    - runtime Vitest 577 pass;
    - `pnpm test:js`, `pnpm typecheck`, `pnpm lint`, clippy and fmt are
      clean;
    - Go's browser tests are unchanged (conformance and trimmed runtime
      pass; React differential 173/181, 8 P2).
  - **Standalone control:** open. It requires published bytes identical to
    Go's, but Rust's layout differs by design (`assets/*-hash.js`, extra
    `.br`/`.gz`, `.krate/publish.json`). Per principle 6 it needs a semantic
    mode for Go-vs-Rust runs, comparing:
    - decoded site files;
    - route sets;
    - DOM equivalence;
    - exit codes and diagnostics.

    Byte mode stays for Go-vs-Go baselines. Keeping the previous `dist`
    after a failed build, where Go empties it, is acceptable: no
    functionality is lost.
    - With the `check` stage skipped, exit codes, unchanged inputs and
      messages match on 10 of 11 stages.
    - Still different: `krate check` (Stage 11), the invalid-content
      error wording, and Go emptying `dist` after a failed build while
      Rust keeps the previous output.
    - Both controls need `KRATE_RUNTIME_DIST` for projects outside the
      repo. Go falls back to `packages/runtime/dist` relative to the
      working directory.

### Stage 9: Production Server, SSR / ISR / Streaming / PPR & API Sidecars (Gate met except the OSS apps)
- **Crates:** `krate-serve` (new; `krate-build` stays the build), plus build
  changes in `krate-ir`, `krate-renderer`, `krate-bundler`, `krate-build`;
  `krate-rs serve|preview|start` in `krate-cli`.
- **Go reference (behaviour only):** `internal/build/serve.go`, `ssr.go`,
  `api.go`, `revalidate_host.go`, `middleware.go`, `serve_pages.go`,
  `serve_hardening.go`, `region_stream.go`.
- **Dependencies:** `tokio`, `hyper` 1 + `hyper-util` (server, graceful
  shutdown, pooled client), `http-body-util`, `httpdate`, `getrandom`,
  `brotli`, `flate2`, `rustix` (process groups). No axum: routing is driven
  by the build's manifest, not by a static route table.
- **Design:**
  - Server core (`server.rs`): one `App` (`Send + Sync`, no globals) shared by
    every connection. Pipeline: `/healthz` and `/readyz`, base path,
    `trailingSlash: "never"` (308) and config redirects, hidden and `.krate`
    paths (404), middleware, config rewrites, API routes, request-time
    pages, prerendered files and dynamic templates, then the nearest status
    page. Security headers (Go's defaults and `security.*`, CSP, HSTS for
    https sites) and config header rules (`has`/`missing`, params) go on
    every response; rules win except over the immutable Cache-Control of
    hashed assets. Responses without a precompressed sibling are compressed
    as they stream (brotli q4, else gzip 6, from 256 bytes, chunk by chunk).
    SIGINT/SIGTERM stop accepting, drain in-flight requests for
    `server.shutdownTimeout` (10 s) and stop the sidecar; a second signal
    exits.
  - What a URL names is a `Site` trait (`site.rs`): `BuiltSite` reads
    `.krate/manifest.json`. Stage 10 implements `Site` over pages it
    compiles on demand (`page`, `shell`, `resolve`, `status_page`,
    `server()`), and reuses the pipeline, rendering, ISR, PPR, the
    sidecar and revalidation unchanged. Nothing assumes a prebuilt site.
  - Static files (`files.rs`): `.br`/`.gz` siblings by `Accept-Encoding`
    q-values with `Vary`, weak ETags per representation, Last-Modified,
    If-None-Match / If-Modified-Since, single ranges with If-Range, 64 KiB
    chunks through a bounded channel (no file held in memory).
  - Request-time pages are shells with holes (`shell.rs`). The build writes
    the whole document; `<!--krate:hole:ID-->fallback<!--/krate:hole:ID-->`
    marks what renders per request: `page` (an SSR/ISR page's body) or a
    runtime component (`rSLOT`), deferred (`:defer`) inside `<Suspense>`,
    where the fallback is the Suspense fallback. The fallback is the build's
    render, so the file still reads as a page on a static host.
  - Rendering (`render.rs`): the sidecar renders the holes and answers
    newline-delimited JSON frames in completion order (html, status,
    redirect, tags, revalidate, noStore). The page hole is awaited first (it
    decides 404/401/403, 307/308, 500 with the nearest status page). Without
    a page hole the document up to the first hole is flushed at once;
    in-order holes follow in document order, deferred holes keep their
    fallback and are swapped in by `<template>` + a small inline script as
    they finish, before the page's scripts, so hydration sees the final
    markup. Runtime holes keep `<!--krate:h:ID-->` delimiters the client
    adopts in place. `<Head>` content and titles of request-time renders
    (async pages, awaited data) are merged into the shell's head with the
    runtime's rules (`head-tags.ts`).
  - ISR (`isr.rs`): the host caches assembled pages (LRU by count and bytes,
    `ssr.maxCacheSize`, `ssr.cacheMemory`, default 512 / 64 MiB) with
    `Cache-Control: public, s-maxage=N, stale-while-revalidate=2N` and
    `X-Krate-Cache` HIT/MISS/STALE. Stale pages are served while one
    background render refreshes them; concurrent misses render once; a render
    that started before an invalidation is not stored; `noStore` renders
    answer `private, no-store`. PPR (`ppr: true`): runtime holes of non-ISR
    pages are cached for `ppr.revalidate` (60 s) in the same cache, so
    revalidation drops them too.
  - Revalidation (`revalidate.rs`): `POST /__krate/internal/revalidate` on
    a separate loopback-only listener with a per-process secret
    (constant-time compare), the contract of the runtime's
    `revalidatePath`/`revalidateTag` (`KRATE_HOST_URL`,
    `KRATE_INTERNAL_SECRET`). Paths (page, pattern, layout) and tags drop
    cache entries, the sidecar's data cache is told the tags and route tags,
    static pages are reported as skipped.
  - Sidecar (`sidecar.rs`, `sidecar.mjs`, our own script, not Go's
    renderer): Node, Bun or Deno (`ssr.ssrRuntime`). It listens on
    `127.0.0.1:0` and reports its port on its first stdout line, so no port
    is chosen ahead of time. Every request carries a random secret header;
    it exits when its stdin closes (a killed host leaves no orphan), runs in
    its own process group (SIGTERM, then SIGKILL after a grace period), and
    is restarted with backoff (100 ms to 5 s). Requests wait for a starting
    sidecar and answer 503 `X-Krate-Error: renderer-unavailable` with
    `Retry-After` when it is down. It installs the runtime's request,
    render-scope and revalidate stores on `globalThis` (the runtime is
    bundled into each server bundle), renders holes, runs API routes (Web
    `Request`/`Response` handlers with awaitable params, Pages Router
    `(req, res)`, streamed bodies, revalidation applied before the response)
    and middleware (`NextResponse` next/rewrite/redirect/respond headers,
    `config.matcher` compiled in Rust).
  - Build changes: request-time pages wrap their body in the page hole and
    the manifest gets ISR windows, `apiRoutes` and `middleware`. A page that
    renders runtime-tier components (`.runtime.tsx`, `@runtime`) becomes a
    streaming page whose holes are only those components; their server
    bundle exports `renderHole(id)` with the props the build evaluated. A
    runtime component with children or props that do not serialize makes
    the whole page render per request. In the browser a runtime module is
    a stub whose components adopt the server markup. Server bundles take
    `Head`, `Suspense`, `Script`, `Style`, `Link`, `Image`, `Icon` and
    `SyntaxHighlight` from `@krate/runtime` as the server renderer's
    (exact-match aliases, `name$`). `src/api/**` routes and `middleware.ts`
    are bundled for Node into `.krate/server`. The build cache version is
    3 (compiled pages carry their holes).
  - CLI: `krate-rs serve|preview [dir] [--config] [--port] [--host]
    [--no-build] [--verbose]` builds then serves, `start` serves an
    existing build (error and hint when there is none). Port: `--port`,
    `KRATE_SERVE_PORT`, `PORT`, `server.port`; host: `--host`,
    `KRATE_SERVE_HOST`, `server.host`.
- **Decisions:**
  - Rust owns the cache, assembly and streaming; the sidecar only runs user
    code. Go's renderer (`server-renderer.ts`) and its server-manifest format
    are not used.
  - A page with runtime components may also hydrate (Go rejects a client
    page importing a runtime component; Rust keeps the component's markup
    through hydration).
  - In-order runtime holes are written in place, not by script as Go does;
    the DOM after load is the same.
- **Gate status (2026-12-17):**
  - Tests: `crates/krate-serve/tests/it/serve.rs` (9: static files, encodings,
    validators and ranges, redirects, header rules and status pages, SSR
    with request headers and on-the-fly compression, ISR
    MISS/HIT/STALE/refresh and revalidatePath from an API route, dynamic
    routes with request-time head, notFound and redirect, streaming order,
    API routes and streamed API bodies, middleware, PPR, the sidecar's
    secret, in-flight requests finishing during shutdown and nothing left
    listening) and 16 unit tests.
  - Browsers: met. `tests/browser.rs` in Chromium, Firefox and WebKit
    (WebKit with `PLAYWRIGHT_BROWSERS_PATH=~/wt/pw-webkit`): the shell, a
    fast runtime component and the Suspense fallback show before the slow
    component (fallback at about 130 ms, slow at 950 ms in Chromium with a
    600 ms component), which then replaces the fallback; the page hydrates
    after that with the runtime markup kept and its counter working;
    request-time title and description; SSR, ISR, the 404 page; no page
    errors.
  - `packages/benchmark/fixtures/krate-ssr-tsx`: met. It builds as a
    streaming page with one runtime hole and serves the per-request widget.
    Release builds, Node sidecar, keep-alive load from one client:

    | Server | 1 connection | 32 connections | Host RSS |
    |--------|--------------|----------------|----------|
    | Krate (Rust) | 1,126 req/s, p50 0.79 ms | 3,501 req/s, p50 7.7 ms, p99 24 ms | 26 MB |
    | Krate (Go) | 815 req/s, p50 1.09 ms | 2,999 req/s, p50 9.0 ms, p99 28 ms | 67 MB |

    Before the one-write frame (same day) Rust did 2,901 req/s at 32
    connections against Go's 3,200.
  - Go comparison (`krate start` of both builds of the server test
    fixture, compared by meaning): 20 requests, no status difference; DOM
    of `#root` after load, title and description equal for every page;
    JSON bodies equal; ISR sequences identical (MISS, HIT, STALE, HIT with
    the new render, revalidate, MISS, HIT). Streaming: Go sends the
    streamed page in one chunk at 605 ms; Rust sends the shell, fast hole
    and fallback at 3 ms and the slow hole at 604 ms. Rust adds the 404
    page and `no-store` to build-internal paths (Go answers plain text),
    and redirects with `./about/` where Go writes `about/` (same target).
  - Five OSS apps: not run. The repository does not name them (only this
    plan mentions them), so there was nothing to build.
- **Remaining:**
  - Size: pages with nothing to hydrate still ship the router and entry
    (Stage 7 follow-up). On the comparison fixture the streamed page is 817
    bytes on the wire against Go's 432 and the 404 page 382 against 344;
    `krate-ssr-tsx` loads 13.5 kB of JS where Go loads none (`@server`
    pages are not yet server-only in the client build).
  - From Stage 6: Krate islands of request-time async pages still mount
    in the browser without server markup (krate-ir renders them at build
    time only); Preact and React islands are server-rendered per request
    since 2026-12-18 (see below). Preact/React props unknown after IR
    evaluation are not rendered per request yet.
  - Not ported: Go API routes and `go:` regions (removed by design).
- **Server options (2026-12-18), `crates/krate-serve/tests/it/options.rs`:**
  - `cors` (Go's corsMiddleware): the same headers, `Vary` and 204
    preflights; Go comparison on one project matched header for header.
  - `server.trustProxy` (Go's forwardedHeadersMiddleware): without it
    X-Forwarded-For/Host/Proto are what the server observed and
    `Forwarded`/`X-Real-Ip` are dropped; behind a trusted proxy the peer
    is appended. Actions read the scheme from it (Secure cookies).
  - API `maxDuration` (and `KRATE_API_TIMEOUT_MS`, 30 s): the build puts
    each route's budget in the manifest; a handler still running at its
    deadline is answered 504 `{"error":"Gateway Timeout"}` and its
    request signal aborts. Go answered the same route (budget 1 s) with
    504 after 3 ms, a Go defect; Rust answers at 1.0 s.
  - Early hints: hyper cannot send a 103, so on HTTP/2 document requests
    to request-time pages (Go's condition) the shell's stylesheet, font
    and module preloads go on the response as `Link` headers, which leave
    before a streamed body.
  - Request-time `generateMetadata`/`metadata` of the page and its layouts
    resolve in the sidecar with the runtime's `resolveMetadata` and merge
    into the head (Go: the same title, description and `og:title`).
  - User-agent documents (`compat.userAgent`, hybrid mode): Go's
    classification, `Vary: User-Agent, Sec-CH-UA`, `Accept-CH`, and the
    `index.modern.html`/`index.legacy.html` sibling when one exists (the
    Rust build writes them since 2026-12-18, see below).
  - Clustering: one sidecar runs `max(1, rendererWorkers, apiWorkers,
    nodeWorkers)` Node workers on one port (round-robin), and cache
    invalidations reach every worker through the primary.
  - Shared cache (`cache: { adapter: "redis", url | urlEnv }`, Go's
    SetCache): the sidecar gets the spec in `KRATE_CACHE`; the host joins
    `<prefix>c:invalidate` with a small RESP client (`rediscache.rs`, no
    TLS), publishes every revalidation it applies (Go's message format,
    so Go and Rust instances interoperate) and applies other instances'
    to its ISR cache; after a lost connection it drops everything.
    Tested with two servers on a local Redis container
    (`KRATE_TEST_REDIS_URL`).
- **Load (2026-12-18, release builds, Node sidecar, one keep-alive client,
  10 s after 2 s warm-up, `~/wt/rust-w1c-scratch/load.mjs`):**

  | Page | Server | 1 connection | 32 connections | Host RSS | Bytes |
  |------|--------|--------------|----------------|----------|-------|
  | krate-ssr-tsx `/` | Rust | 1,209 req/s, p50 0.73 ms | 3,306 req/s, p50 8.3 ms, p99 24.7 ms | 29 MB | 1,287 |
  | krate-ssr-tsx `/` | Go | 847 req/s, p50 1.04 ms | 2,950 req/s, p50 9.4 ms, p99 26.4 ms | 68 MB | 3,195 |
  | streaming `/stream/` (50 ms slow runtime component) | Rust | 19 req/s, p50 52.4 ms | 614 req/s, p99 56.7 ms | 18 MB | 1,385 |
  | streaming `/stream/` | Go | 19 req/s, p50 52.9 ms | 608 req/s, p99 59.0 ms | 61 MB | 982 |

  The streamed page is larger in Rust because it streams (swap script and
  template); Go sends that page in one piece. A `<Suspense>` page whose
  boundaries wait on per-request promises (the streaming test fixture)
  is not comparable: Go serves its build-time file and renders nothing.
  - Not needed: Go's `krate start` does not proxy external rewrite
    destinations (it applies them as a path), so there is nothing to
    match; `@server` pages already load no JS (krate-ssr-tsx: 0 B, as Go).
- **Server actions (2026-12-18):** `krate_bundler::actions` discovers
  `"use server"` modules (the MCP tools use the same code) and gives each
  export Go's id. At build time an action import folds to its endpoint URL,
  so `<form action={save}>` renders `action="/__krate/action/<id>"
  data-krate-action method="post"` (`formaction`/`formmethod` on buttons)
  and a `useActionState` form gets Go's `__krate_args`/`__krate_return`
  query. Page, island and server page bundles get the runtime's proxy
  (`__krateAction(id)`) in place of the module (a virtual module), so action
  code is only in `.krate/actions/<name>-<hash>.mjs`, listed with the
  bound-argument key in `.krate/actions/manifest.json`. The host guards
  `POST /__krate/action/<id>` (Go's action_handler.go: POST, same origin,
  `server.maxBodySize`, `no-store`, a sanitized return path), the sidecar
  runs it in Go's wire format (fetch envelope, digests, cookies(),
  redirects, notFound/forbidden/unauthorized, revalidation before the
  answer, sealed bound arguments), and a native post that called
  notFound() gets the site's status page. The sealed `krate_flash` cookie
  is opened by the host (AES-256-GCM, `ring`) and its state rendered into
  the next page as Go does. Tests: `crates/krate-serve/tests/it/actions.rs`
  (5 HTTP tests and Go's two React 19 server fixtures plus a no-JS post in
  Chromium, Firefox and WebKit). Go comparison on the examples app
  (`/react-actions`): same ids and form attributes, same direct-call JSON,
  303 targets, flash cookie and notice, 405 and 403. Inline actions
  were added later the same day (see below). Not ported then: inline
  (function-level) `"use server"` actions, which list in the MCP tools but
  are not hoisted yet. Dependencies: `ring` (krate-serve) and `getrandom`
  (krate-bundler), both already in the lockfile.
- **Suspense streaming (2026-12-18):** a page that uses `<Suspense>` and
  states no mode streams, as in Go (`usesSuspense`); one whose boundaries
  hold runtime components keeps streaming through its runtime holes.
  Without runtime holes the page renders per request with
  `renderToStreamAsync` (`@krate/runtime/server`): a top-level boundary
  whose content is still pending once the current work settles renders its
  fallback between `<!--krate:h:ksN-->` markers and its content goes to the
  sink; the sidecar writes the page frame (with `defer: [ids]`) and then one
  frame per boundary in completion order; the host sends the document with
  the fallbacks at once and each boundary as a `<template>` swap, scripts
  last. The swap renames a boundary's markers to `k:ksN` (and a boundary
  that resolved at once is written with them), which the client adopts as
  server content; when the client's own render of that content suspends
  (data it loads again), the server markup stays until it is ready, as in
  React, instead of the fallback. The server React shim gains
  `useState`, `useReducer`, `useRef`, `useMemo`, `useCallback`,
  `useDeferredValue` and `useSyncExternalStore` with React's server
  semantics, and `use(promise)` suspends (the renderer renders the
  component again once it settles). Server bundles import the built-in
  tags a module uses as globals (`<Link>`, `<Head>`), as the client compile
  does. Examples `/react-suspense`: Go answers 200 in 42 ms with the
  build's file (fallbacks baked, the content left to the client; the 503
  expected from Go did not reproduce on this build); Rust sends every
  fallback at about 100 ms and the boundaries at 0.78, 0.98 and 1.29 s
  (promises of 0.7, 0.9 and 1.2 s; a second request renders the settled
  module-level promises inline). Tests: `crates/krate-serve/tests/
  streaming.rs` (classification, chunk order, concurrent streams, and
  hydration in Chromium, Firefox and WebKit: no fallback comes back, the
  page is live, no errors) and `packages/runtime/src/server-stream.test.ts`.
- **Wave 1C session 2 (2026-12-18), branch t3/rust-server-feature-parity
  rebased on feat/rust f4818760.** Checked per item with the narrowest
  test (the orchestrator runs the gates after merging):
  - Portable server (`krate-rs deploy --target node|vercel|netlify|
    cloudflare`, `crates/krate-build/src/deploy/server.rs`): the runtime's
    createKrateHandler runs unchanged (Go is unaffected); the deploy
    writes Go's KrateServerData from the Rust manifest: hole shells become
    `suspense:page` / `region` / `suspense` regions that keep the
    `<!--krate:h:ID-->` markers (the client hole stub now steps over the
    region comments), page bundles are wrapped so `default` renders the
    page in its layouts and each runtime hole is a server export (run in
    the request's scope), and the Rust API, middleware and action bundles
    are imported as they are. One file per target (rolldown
    `code_splitting: false`, `Platform::Worker` for Cloudflare). The node
    target writes `.krate/server/server.mjs`; vercel, netlify and
    cloudflare write Go's function layout, routes and settings. Tests:
    `crates/krate-serve/tests/it/deploy.rs` (node server.mjs over HTTP plus
    one Chromium hydration of the streamed page; the vercel function via
    handleRequest), deploy unit tests. The limits noted here (failing
    holes, Suspense-only pages, native addons, outputFileTracingIncludes
    and instrumentation.ts) are closed in Wave 2C (below).
  - Island SSR on request-time async pages: the server bundle carries
    the Preact and React island modules with their renderers, in import
    contexts of their own (page code keeps the server shim and JSX;
    Preact islands get Preact's compat and JSX and bundle the packages
    they reach, via a new `ImportContexts::external`; React islands real
    React). `krate:islands` fills each host (`data-ssr`, Preact's useId
    mask, React's identifierPrefix per use). Tests: bundler
    `async_islands` (request-time render), `crates/krate-serve/tests/
    islands.rs` (force-dynamic page through the server; Chromium keeps
    the server elements through hydration).
  - Client components without a "use client" wrapper in async pages and
    layouts: a tag whose component hydrates is a Krate island, followed
    through barrels, renamed exports, compound parts, namespace imports,
    `lazy()` and functions that make components. What the build cannot
    follow is a KR7110 warning. A page with state under an async layout is
    one island: its server entry renders the host (no alias of the page
    module, which the island itself imports) and passes the props its
    signature names, so a static page stays prerendered. Only modules the
    server tree renders from start Krate islands (`server_targets`); lazy
    and scheduled ones are `import()`ed by the page's entry; a component
    with only the handlers of its props is one per use (`prop_events.rs`).
    Tests: bundler `async_islands` (`client_components_*`,
    `a_client_page_*`, `only_the_server_tree_*`, `handlers_from_props_*`).
  - `<Icon>` in server bundles (`crates/krate-bundler/src/
    server_icons.rs`; Go leaves an empty span): the bundle carries the
    icons its modules can name, filled in after bundling, with the static
    render's markup and KR8840 for a name on a tag that does not exist.
    Test: `icons_in_pages_rendered_by_a_server_bundle`.
  - An island that cannot be bundled for the server is left to the
    browser on its own (KR8008 with the module and the reason; Go drops
    them all without a message): `bundle_with_islands` in
    `server_islands.rs` halves the set until it has the ones that fail.
    Test: `an_island_the_server_cannot_bundle_leaves_the_others_their_html`.
  - Not-found and error pages (`App::status_page`, `render_status`):
    under an async layout they render for the request, the error page too
    (Go prerenders that one without the layout). `renderError` of its
    bundle leaves out the layouts that fail. The digest is made in
    `sidecar.mjs`; a prerendered error page has a placeholder for it
    (`krate_diag::ERROR_DIGEST`). An error page that takes `reset` or
    `retry` hydrates, and both reload. Tests: serve `status_pages`.
    Deploy targets do the same through `segments[].dynamic`
    (`server-handler.ts`): a not-found page whose layout fails is the 500
    page there too, and one whose layout redirects is that redirect.
  - `error.tsx` in the browser (Go's generated boundary layout):
    `Page::errors` lists the error pages around a page, and the entry puts
    `ErrorBoundary` of `js/error-boundary.js` around the content of each.
    The HTML has `<!--krate:error:N-->` marks where that content is
    (`Hooks::errors` in the static render, `KrateSegment` in server
    bundles), so no element is added. A page without an entry has neither.
    On async pages an island that fails replaces the segment around it, by
    the same marks (Go catches nothing there), and `reset` reloads. The
    boundary imports the runtime's owner tree from its own modules, not
    through the `krate:runtime` facade, or every page would load it; the
    hooks it sets in `signal.js` and `effects.js` are in the chunk all
    pages share (+0.17 kB gzip for the other pages of such a site, nothing
    for a site without `error.tsx`). onMount callbacks are caught too,
    through `krateMountGate`. Preact and React islands keep their errors
    and show Go's "This component could not load."; a prop the page fails
    to compute goes to the page's boundary (Go computes it in the
    island). Tests: serve `error_boundary`, routes `error_boundaries_of_
    nested_directories`.
  - Inline `"use server"` actions (`crates/krate-bundler/src/
    inline_actions.rs`, Go's inlineaction): hoisted into action bundles
    with Go's names and ids, captured values as leading parameters,
    module-level declarations copied; replaced by the endpoint URL for
    build-time evaluation, the runtime proxy in client and island
    bundles, and in server bundles a call that seals captures into a k1.
    token (AES-256-GCM, action id as AAD) the sidecar opens for that
    action only. KR7001 for captures in a prerendered component, in a
    "use client" module, class methods and `this`. Tests: unit tests and
    `crates/krate-serve/tests/it/inline_actions.rs` (Go's E2E scenario).
    Preact island action forms and KR7001 for a capturing inline action
    in a React-package island module: done in Wave 2C.
  - Plugin serve hooks: ServeRequest and ServeResponse with Go's wire
    JSON and merge rules, complete responses only (streamed renders pass
    through), on krate-rs serve, start and dev (`krate_serve::ServeHooks`,
    bridged by `krate_dev::plugin_serve_hooks`). Test:
    `crates/krate-serve/tests/it/serve_hooks.rs`. Go-runtime (binary)
    plugins are not run by the Rust plugin host at all.
  - compat modes and UA siblings: `compat.mode` reaches the build (CSS
    signals styled modern, legacy or hybrid; Go's class shim and no-JS
    reveal); with `compat.userAgent` in hybrid mode pages with CSS signals
    also get `index.modern.html` and `index.legacy.html`. Test:
    `crates/krate-serve/tests/it/ua_documents.rs`.
  - Dev: a new or changed `"use server"` file is discovered while the
    server runs (action bundles rebuilt, pages dropped when the set of
    actions changed; a first action without the renderer restarts with
    one). Tests: two cases in `crates/krate-dev/tests/it/dev.rs`.
- **Wave 2C (2026-12-19):** portable server and serve:
  - A failing runtime component keeps its build-time markup (checked
    against Go's binary: 200 with the baked markup). server.mjs already
    did; `krate start` answered 500 on an ISR page and now sends the
    build-time page uncached. Tests: `serve.rs`, `deploy.rs` (/flaky,
    /flaky-isr).
  - Suspense-only pages stream through server.mjs: a page module with
    `__krateStream` (added by the Rust deploy adapter; Go never emits it)
    goes out with its fallbacks, then each boundary, then the scripts
    (`server-handler.ts` streamPage, `ssr-core.ts` renderPageStream).
    Tests: `deploy.rs`, `server-handler.test.ts`.
  - Node target: packages in serverExternalPackages and those whose native
    addon a bundle attempt fails on stay imports and are copied with their
    dependencies into a node_modules beside server.mjs; the
    outputFileTracingIncludes files are copied there; instrumentation.ts
    register() runs before the server listens. The one-file targets name
    the native package and warn about the node-only parts
    (`deploy/trace.rs`, test `deploy.rs`).
- **Route order (2026-12-18):** serve and dev sort routes by one key: the
  segment ranks (static, dynamic, catch-all, optional catch-all, the end
  of the pattern first), then the pattern text, as Go breaks ties. Route
  groups are removed from patterns and parallel-route slots are not routes,
  in both. Go's comparator orders some patterns that cannot match the same
  URL differently (it puts a longer pattern first); a test ports
  `compareRouteSpecificity` and checks that serve picks Go's route for every
  probe URL (`site::tests::route_order_picks_what_go_picks`).
  - Windows: process groups and signals are Unix-only; the sidecar still
    exits on stdin close there, untested.

### Stage 10: Dev Server, Watcher & HMR / SSE Reload (Gate met on Linux; fix round done)
- **Crates:** `krate-build` (`dev`: pages built on demand) and `krate-dev`
  (new: the server's `Site` over them, the watcher, the reload stream),
  plus hooks in `krate-serve`, a served-runtime mode in `krate-bundler` and
  `krate-rs dev` in `krate-cli`. The server side is its own crate so
  `krate-build` stays free of tokio and hyper.
- **Go reference:** `internal/build/dev.go`, `dev_startup.go`, `devcontent.go`.
- **Dependencies:** `notify`.
- **Scope:**
  - Debounced file watching, startup fingerprint reconciliation, overflow
    recovery (including Windows NTFS coarse-mtime directory enumeration),
    `Server-Timing` revision resume over SSE, error overlay, and targeted
    invalidation of affected pages + SSR module graphs.
  - **Lazy, on-demand pages (like Next.js).** Go builds every page at dev
    startup (`BuildAll`). Rust does not: startup only reads the config,
    plans routes (`plan_pages`) and starts the server, so time to first
    response no longer grows with the number of pages. A page is compiled,
    bundled and rendered on its first request, then kept until one of
    its recorded inputs changes.
    - **Per-page state.** Each route has an entry that is not built, building,
      ready (HTML, client bundle, CSS, inputs) or failed (diagnostics for
      the overlay). Concurrent requests for the same route share one
      build (single-flight). Builds of different routes run in parallel on
      the rayon pool, sharing the module cache, resolver and tier analyzer
      (all `Send + Sync`).
    - **Invalidation.** It reuses Stage 8's page inputs. A changed file
      marks the ready pages that read it stale. Only pages open in a
      browser (subscribed over SSE) are rebuilt right away and reloaded;
      other stale pages rebuild on their next request. Config, lockfile or
      runtime changes drop every entry.
    - **Shared output, made lazily.** The client and island bundles are
      per page in dev, with no cross-page chunk splitting and no runtime
      trimming (the full runtime is served once and cached by the
      browser). Collections load on first read. Tailwind scans the
      sources but generates CSS only for the pages built so far, adding
      classes as pages build. Sitemap, feeds, `llms.txt`, docs search and
      Pagefind are produced when requested.
    - **Dynamic routes.** The route module is compiled once and any param is
      rendered on request (Next's `dynamicParams`). `generateStaticParams`
      is not required in dev; a param it does not list gets a dev warning,
      not a 404.
    - **Router and prefetch.** Client navigation and link prefetch request a
      page's payload, which builds it. Prefetch builds run at low priority
      and never delay a navigation's build. The SPA router shows the
      overlay for a page that fails to build instead of a full reload loop.
    - **Errors.** Only visited pages report errors. The terminal shows
      each page's build as it happens. `krate dev --eager` keeps Go's
      behaviour (build everything at startup), and an idle-time warm-up
      (off by default) builds unvisited pages in the background at low
      priority, so errors still surface without blocking requests.
    - **Memory.** Ready entries are kept in an LRU limited by count and bytes;
      an evicted page is rebuilt from the module cache on its next
      request.
- **Exit gate:**
  - The delayed-subscription browser reload test and the repeated-save
    freshness probe pass on Linux, macOS, and Windows.
  - Lazy pages:
    - On the 1000-page fixture, the first response arrives in well under
      the full-build time, and a cold page request costs about one page's
      build.
    - Concurrent first requests to one route build it once.
    - An edit rebuilds only the open pages that read the changed file;
      other pages update on their next request, and their HTML and
      assets match a clean `krate build`.
    - `--eager` matches Go's startup behaviour.
- **Design:**
  - Startup reads the config, scans the pages directory (`DevSession::open`),
    starts the watcher and binds the server. Nothing is built: on the
    1000-page fixture the server listens 60 ms after the process starts.
  - `krate_build::dev::DevSession` resolves a URL to a `Target` (route,
    concrete page, mode) and builds it with the bundler stage for one page
    into a private staging directory, then renames every file into
    `.krate/dev-out` (hashed names are equal for equal content; a rename
    never shows half a file) and adds the dev client before `</body>`. A
    recording `BuildCache` wrapper collects what the page read; the
    client, island and server bundles' inputs are added. Collections, the
    disk cache and the docs plugin's routes load on the first build. The
    build cache can forget digests, drop one page's record, and finds
    records stored earlier in a session.
  - The whole runtime is served, not bundled: `AppConfig::runtime_url`
    makes the bundler import `<runtime dist>/x.js` as
    `/_krate/runtime-<version>/x.js` (`BundleRequest::served`), so a page
    bundles only its own code, the browser loads the untrimmed runtime
    once, and the files are cached as immutable (the version hashes the
    dist). The page's client helpers stay trimmed. Dev output is not
    minified (`KRATE_DEV_MINIFY=1` minifies like the build).
  - `krate_dev::DevSite` implements `Site`. Each page has an entry:
    building (a flight with a `watch` channel), ready (the build, its
    input digests, the request-time page record) or failed (diagnostics).
    Concurrent requests join the flight. Builds run on build slots (half
    the cores, 2 to 8 threads); priority is read when a slot picks a job,
    so a navigation raises a queued prefetch (`Sec-Purpose`/`Purpose:
    prefetch`, `X-Krate-Prefetch`), and low-priority jobs (prefetch, the
    idle warm-up) use one slot at most.
  - Server hooks (defaults keep `BuiltSite` unchanged): `intercept` (the
    dev endpoints), `prepare` (runs before dispatch: builds the page, or
    answers the error page of a failed one), `stamp` (the
    `Server-Timing: krate-revision` of a document, taken when its request
    arrives), `needs_sidecar`. The pipeline, rendering, ISR, PPR, the
    sidecar and revalidation are Stage 9's, unchanged.
  - Invalidation: the watcher (notify; root non-recursive, each top-level
    directory recursive except node_modules, hidden and output
    directories) debounces 75 ms, flushes after 8 windows of continuous
    writes, and asks for a rescan on overflow or errors. A batch marks the
    ready entries that read a changed file stale. Entries open in a tab
    build again at once (`build-start`, `build-end`, then `reload` with
    their route patterns); the rest are dropped and build on their next
    request. A build that read a file changed while it ran is dropped with
    its cache record and built again. A rescan compares the recorded input
    digests, scans the routes again and reloads collections. Pages added
    or removed and collection edits drop every entry. Config, env,
    `package.json`, middleware and API route set changes restart the
    server (as Go does); lockfile and runtime changes drop every entry.
    The startup snapshot of the restart-trigger files is compared once
    the watch is on.
  - Open tabs: the document's bootstrap names its page key in the stream
    URL (`/__krate/hotreload?page=`), else the stream's Referer is used.
  - The reload stream speaks the runtime dev client's protocol unchanged
    (`connected` with `resume`, `reload` with `pages`, `build-error`,
    `build-start`, `build-end`, `client-error`). A subscriber's revision
    (`?since=`, `Last-Event-ID`) that is not the current one gets one
    catch-up `reload`; a tab on a failed page gets its `build-error` at
    once; a slow subscriber's backlog becomes one full reload; every
    stream ends when the server stops. Also `/__krate/client-error`,
    `/__krate/status`, `/__krate/state`, `/__krate/open` (loopback or
    configured host names only, no foreign Origin).
  - Failed pages answer 500 with their diagnostics and the dev client,
    which shows the overlay; only visited pages report errors. The SPA
    router falls back to a full navigation on a 500, which lands on that
    page (no reload loop).
  - Dynamic routes: a static route builds once per URL with that URL's
    params; a param `generateStaticParams` does not list builds with a
    warning, `dynamicParams = false` keeps the 404. A request-time
    dynamic route builds its template once and the sidecar renders every
    param. Its server bundle is rewritten in place, and the sidecar (hot
    mode) imports it again by mtime; ISR entries are dropped on rebuild.
  - API routes and middleware are bundled once at startup and again when
    a file they read changes.
  - Site files (sitemap, robots.txt, feeds, `llms.txt`, docs data and
    search) are written on their first request after a change, from the
    planned routes and the heads of the pages built so far (unbuilt pages
    count as indexable). Pagefind builds the docs pages first.
  - `--eager` plans every page (with `generateStaticParams`) and builds
    them in one bundler run before binding, as Go does. `--warm` builds
    unvisited pages one at a time at low priority after 1 s without
    requests. Ready entries are kept in an LRU by count and bytes
    (`KRATE_DEV_MAX_PAGES`, default 2048; `KRATE_DEV_MAX_MB`, default 512);
    open pages are never evicted.
  - CLI: `krate-rs dev [dir] [--config] [--port] [--host] [--open] [--qr]
    [--repl] [--verbose] [--out-dir] [--eager] [--warm]`. Port: `--port`
    (a busy port is an error), else `devServer.port`, `server.port`, 3000
    (a busy port moves on, up to 20). `--qr` prints the network URL
    without drawing a QR code.
- **Decisions:**
  - The serve-time fallback templates and `staticOnlyRoutes` of the build
    are not used in dev: any param renders (Next's `dynamicParams`).
  - Tailwind (fix round): the build generates Tailwind, and dev uses the
    same project object. Like Go and the build, it scans the scan
    directories (`src` by default), so a dev page's sheet covers the
    whole source tree from the first page; source files outside them are
    added as the pages that import them build. A stylesheet edit reads
    the `@theme`/`@utility` directives again.
  - Fixed on the way: `runtime_facade` parsed the client prelude once per
    runtime name (15 ms per production build, 166 ms with a whole
    runtime); `krate-rs build` of the 1000-page fixture went from 2.0 s
    (Stage 7 table) to 1.2 s. Event streams are no longer compressed.
- **Gate status (2026-12-17, Linux):**
  - Tests: `crates/krate-dev/tests/it/dev.rs` (10: on-demand builds and
    single-flight, open-page-only rebuilds, the missed-revision catch-up,
    failed pages and recovery, SSR and API routes with edits, `--eager`,
    the LRU, the warm-up, site files, overflow rescans) and 7 unit tests;
    `tests/browser.rs` drives Chromium, Firefox and WebKit (WebKit with
    `PLAYWRIGHT_BROWSERS_PATH=~/wt/pw-webkit`): all three pass.
    - Delayed subscription (Go's
      `TestBrowserDevReloadBetweenDocumentAndSubscription`, ported): the
      dev client is held until the page was edited and rebuilt; the tab
      catches up with exactly one reload (2 streams).
    - Repeated-save freshness: 24 alternating saves with a tab open; the
      last one shows 160-430 ms after it (debug build); over HTTP four
      readers in a row see it and the tab's last `reload` names their
      revision. A broken save shows the overlay without a reload and the
      fix reloads.
    - Firefox and WebKit report imports a reload cuts off during the save
      storm and the catch-up reload; the test keeps those apart and
      requires none in the other phases.
  - macOS and Windows: not run (no machines here). Process groups and the
    sidecar are Unix-tested only; notify's backends there are untested.
  - 1000-page fixture (`p/pageN`, each with one of ten interactive
    components, and a layout), release builds:
    - First response 0.13-0.14 s after the process starts (listening at
      0.06 s), against 1.2 s for `krate-rs build`.
    - A cold page costs 38 ms (compile 17, client bundle 14); a warm one
      0.9 ms. A 1-page site's `krate-rs build` is about 0.15 s, mostly
      process start-up.
    - 32 concurrent first requests to one cold page: one build, one body,
      108 ms in all.
    - With tabs on page500 (reads Card0) and page501 (Card1) and page510
      (Card0) built but not open, an edit to Card0 builds page500 only,
      reloads in 115 ms, keeps page501, and drops page510, which is fresh
      on its next request.
    - Equivalence with a clean `krate-rs build` by meaning (`#root`
      markup with scripts dropped and hashes removed, title, description,
      linked CSS; dev with `KRATE_DEV_MINIFY=1`): 1001 of 1001 pages
      equal. On `examples/` (pruned of its two Go-component pages): 51
      pages, 42 equal and 9 with the same CSS rules in a different order
      (the build orders a page's sheets by its shared-chunk layout, a
      one-page bundle by import order); all 50 routes load in Chromium
      without failed requests, the only page error being the one the
      `react-class` demo throws on purpose, which the build shows too.
- **Go comparison (`krate dev`, same fixture, same machine, medians of 3
  runs, release binaries; edit = a component one open page reads, with an
  SSE subscriber on that page):**

  | | Rust lazy | Rust `--eager` | Go |
  |---|---|---|---|
  | Listening | 0.06 s | 1.42 s | 0.96 s |
  | First page | 0.13 s | 1.44 s | 1.03 s |
  | Cold page | 38 ms | 1.5 ms | 1.2 ms |
  | Warm page | 0.9 ms | 1.4 ms | 0.9 ms |
  | Edit to reload event | 113 ms | 114 ms | 193 ms |
  | Edit to fresh document | 118 ms | 117 ms | 197 ms |
  | Stale page not open, next request | 40 ms | 48 ms | 1.6 ms |
  | RSS (peak) | 52 MB (52) | 127 MB (127) | 117 MB (130) |

  (Superseded by the fix round below: `--eager` and the stale page are
  now at Go's time.) Rust was slower in two places. `--eager` starts 0.46 s later than Go: one
  bundler run for 1001 pages takes about 1.1 s (client bundling 0.6 s),
  then publishing 3000 staged files about 0.2 s. And a stale page that
  was not open costs one build on its next request (40 ms) where Go
  rebuilt it with everything else at edit time; that is the lazy design.
- **Fix round (2026-12-18, branch `t3/fix-rust-go-parity-regressions`):**
  - The bug hunt's 17 findings and the Stage 9 regressions are fixed
    with regression tests (Tailwind and `@import`, the CSS scope API,
    let/var refs, context reads, no JS on static pages, the router and
    `<Link>`, Slot and `asChild`, `showIf`, evaluator factories, imported
    `Image` src and image speed, list markers, HTML minify, diagnostics,
    `llms-full.txt`, enums and namespaces, component names in errors,
    `/.krate/*` 404s, client pages importing runtime components).
  - D1 stylesheet edits: a rebuild whose read files are all stylesheets
    is sent as `cssOnly`, and the dev client swaps the sheets with no
    reload (Chromium 76 ms, Firefox 76 ms, WebKit 111 ms from save to
    the new colour; before, every edit reloaded the tab).
  - D2 overlay API: `/__krate/dev/{info,code,route,routes,activity,logs,
    source,html,fix,action}` with Go's payloads, methods and errors; the
    bootstrap names it. (The fix engine, island ids and budgets and
    sidecar output followed in Wave 2A.)
  - D3 text patches and QR: text-only edits of an open static page carry
    Go's `textPatch` (a port of `devLabelPatch`) and apply without a
    reload; Go's QR encoder is ported (checked against Go's symbols) and
    the banner prints the network URL as Go does.
  - D4 collection edits: each page keeps its collection reads and their
    digest; an entry edit drops only the pages whose reads now differ
    (and pages whose client code embeds collections).
  - D5 one route order for the server and the dev server.
  - D6 Tailwind in dev (see Decisions).
  - D7 the sidecar starts from `page_module_info`, the analysis the build
    uses, so a request-time page needs no restart.
  - D8 speed: stale pages that no tab shows rebuild in the background
    after an edit (middle priority, every slot but one), so their next
    request is warm; `--eager` writes into the output directly and the
    dev client tags go in through the document hook. On the 1000-page
    fixture (release, medians of interleaved runs): `--eager` to the
    first response 0.89 s (Go 0.90 s; before 1.11 s); the first request
    to a stale page that was not open 1.1 ms (Go 1.0 ms; before about
    40 ms); lazy first page 0.10 s.
  - D9 sheet order: on all 51 `examples/` routes every standard computed
    property is equal between dev and the build in Chromium. Only
    custom-property text differs (`#fff` against `#ffffff`, as the build
    minifies; Tailwind theme variables no element on those pages uses),
    and the CSS signals demo's anchor-name hash (consistent within each
    page).
- **Wave 2A (2026-12-19, branch `t3/rust-server-feature-parity`):** the
  dev server's remaining Go features, each with a regression test and,
  where behaviour matters, compared with Go's binary on the same fixture
  (debug builds; no gates run here).
  - Discovery and log: `.krate/dev-server.json` (`{pid, host, port, url,
    startedAt, logFile}`, removed on exit if it names this process) and
    `.krate/dev.log` (Go's UTC prefix, no colour codes, truncated past
    4 MiB; on Unix stdout and stderr are teed at the descriptor level, so
    sidecar output is logged too). `/__krate/state` carries Go's
    DevSnapshot fields (pid, buildOk, built, a flat diagnostics list,
    clientErrors with their time, rebuilds, lastEventAt); every finished
    page build counts as a rebuild. `changed` has the files of the last batch
    of changes that was handled, and `busy` counts the pages that build or
    will because of an edit: the tests wait for these instead of a time.
  - MCP: `dev_server_status`, `get_errors`, `get_logs` and `dev_server`
    (krate-tools `mcp/devtools.rs`), as Go's `mcp/devserver.go`.
  - `/__krate/dev/fix` runs `krate fix`'s engine (krate-tools) with Go's
    payloads; the route panel lists island ids (the bundler records the
    ids each island entry mounts) and `checks.budget` with its usage.
  - Sidecar output reaches the log panel as `ssr` (Go host output as
    `go`); restart-sidecar restarts the sidecar or the Go host in place.
  - Community plugins run in dev: BeforeBuild and GenerateRoutes when the
    session loads, the page hooks and AfterBuild per build, docs Markdown
    transforms; hooks see `devMode`. A plugin code edit reloads them (Go
    keeps the old code until a restart).
  - A page that turns request-time, or added actions, starts the sidecar
    in place (`App::ensure_sidecar`) instead of restarting the server. A
    docs content edit drops only the pages whose inputs or collection
    reads changed, unless the docs routes changed.
  - Network URLs: one per local IPv4 address, private first (Linux reads
    `/proc/net/fib_trie`); the bind host falls back like Go's
    `devBindHost`, so a loopback server says "not exposed" (it printed an
    unreachable URL before).
  - Go API routes (`src/api/*.go`): scanned, scaffolded into
    `.krate/goapi` and compiled into `.krate/goapi-server` like Go's
    gohost, with `.krate/goapi-routes.json`; `krate-rs build` compiles the
    host, `start` and `dev` run it on a private Unix socket (TCP
    elsewhere) and route matching requests to it first, with Go's 405 and
    OPTIONS answers; dev rebuilds and restarts it on a `.go` edit.
    Portable deploy targets refuse it, as Go does. Same statuses, bodies,
    Allow headers and manifest as Go's binary on the examples' routes.
    Go components still refuse (KR8010).
- **Remaining:**
  - macOS and Windows runs of the browser tests and the probe, including
    NTFS coarse mtimes (the rescan compares content digests, not mtimes).
    The dev log tee is Unix-only (elsewhere only the dev server's own
    lines are logged); the network URLs outside Linux are the default
    route's address; the Go host on Windows uses loopback TCP (untested).
  - Not ported: the dev snapshot for anonymous probes, Go components
    (removed by design), native dev frames.
  - Lost events still drop every page.

### Stage 11: Plugins (JS + WASM), Quality Checks, Deploy & Media (Met)
- **Crates and layout:** `krate-build` (`plugins/`, `check/`, `deploy/`),
  `krate-jseval` (`Session`), `krate-tools` (`fix/`), `krate-cli`
  (`check`, `fix`, `deploy`). Plugins, checks and deploy sit in
  `krate-build` because the build runs them (hooks during the build, the
  `checks` gates before publication, deploy after it); `krate fix` is a
  source codemod and lives with the other source tools in `krate-tools`.
- **Go reference:** `internal/plugin`, `internal/pluginapi`,
  `internal/check`, `internal/fix`, `internal/deploy`, `internal/ogimage`,
  `internal/scene3d`.
- **Design:**
  - JS plugins (`plugins/`): each module (`plugins[].module`, and
    `markdown.plugins`, which the config turns into
    `markdown-transform-<n>` plugins) is loaded once per worker into a
    `krate_jseval::Session`: a QuickJS runtime that keeps the module and
    a driver loaded and calls `__krateInvoke(hook, options)` per hook. The
    module graph is resolved and compiled by krate-jseval (oxc), not
    bundled. Sessions are not `Send`, so a pool of worker threads (up to
    8, started on the first call) owns them; page workers queue calls.
    The `krate` object (root, outDir, pagesDir, dev, pages, version,
    config, resolveFile/readFile/emitFile/writeFileToRoot/injectHead/
    injectCSS/log/warn) and the result object match Go; capability
    failures throw a catchable TypeError with Go's message; per-call
    state never leaks between calls. Path rules (`plugins/api.rs`, Go's
    pluginapi): lexical and symlink escape checks, node_modules
    resolution through oxc_resolver.
  - Hooks in the build: BeforeBuild and GenerateRoutes before planning
    (generated TSX pages join the routes; plugin route pages are written
    into the staged output); AfterParse once per page module before the
    pages compile: the hook gets the page's AST document
    (`krate_frontend::astdoc`), and an edited document is printed back to
    source by `krate_frontend::astprint` (Go's astprint, on the document),
    reparsed, and served to every reader of the page through a module
    source overlay; AfterRender on the page's own HTML (the renderer reports the byte range
    the page instance wrote inside its layouts, so the edit lands where
    Go's does), then AfterMarkdownParse for .md/.mdx pages; AfterPage in
    the document hook; AfterBuild before the manifest, its
    `krate.readFile`/`resolveFile` reading paths under the output
    directory from the staged output (Go writes the output directory as it
    builds). Docs pages get the `markdown.plugins` transforms per Markdown
    segment, as in Go.
    Injected CSS becomes one shared `/_krate/plugin.<hash>.css` per
    distinct text (Go appends it to every page's CSS). Markup a hook adds
    around the page's HTML is bracketed by `<!--krate:plugin-->` comments
    and the runtime's adoption cursor passes over them (the one
    packages/runtime change of this stage), so hydration keeps it. The
    page cache is off when a plugin has a per-page hook. Hook failures are
    build errors naming the hook, page and plugin.
  - WASM plugins: Go has no WASM plugin host (its compiled plugins were
    Go subprocesses, removed by principle 5), so none is added and no
    wasmtime/wasmi dependency is taken.
  - Checks (`check/`): the 23 built-in rules over html5ever's parse
    (scraper), parsed and checked per page on rayon, the site-wide
    duplicate title/description rule, custom JS rules in sessions on
    worker threads, Go's report format and fail-on. `krate-rs build` runs
    the configured gates over the staged output before publishing (a
    failing gate keeps the previous output); `krate-rs check` builds,
    then checks the published output with the defaults when `checks` is
    absent; `--no-build` checks the output as it is. Page weights come
    from the build's own page records (all scripts the page loads, its
    entry, its island chunks, its stylesheets).
  - Fix (`krate-tools/fix`): the four safe rewrites (KR5002, KR5005,
    KR5007, KR7125) on the oxc AST with Go's positions, report and
    idempotence; `plan_with_codes`, `plan_file` and `apply_file` back MCP.
  - Deploy (`deploy/`): netlify and cloudflare (`_redirects`,
    `_headers`, the 100-rule Cloudflare cap), vercel (`vercel.json`),
    gh-pages (`.nojekyll`, root 404) and docker (the same multi-stage
    Dockerfile; the image runs `krate start`). Immutable Cache-Control
    rules come from the output's hashed names (one shared matcher,
    `krate_config::paths::is_hashed_asset`, also used by krate-serve), so
    `/assets/*` is one rule where Go lists files. The node target serves
    the output with `krate start` (the Rust server). A static deploy
    removes the server-only `.krate` output but keeps its `publish.json`
    (a file list): the next build recognises its own output by it.
  - Metadata routes (`metaroutes.rs`, Go's metadataroutes.go):
    sitemap.ts, robots.ts and manifest.ts render with the runtime's
    renderers; opengraph-image and twitter-image files (ImageResponse JSX
    or a ready-made image) build once per param set (the planned pages'
    params, else the route's own generateStaticParams) and feed the pages
    of their URL directory and below. icon and apple-icon files follow
    Next.js (Go has none) and become icon links. A root sitemap.ts or
    robots.ts wins over the plugin and config (KR7133). Route modules run
    on the embedded engine with an ImageResponse and JSX shim and the
    project's env; a module that needs fetch or a Node built-in runs on
    Node.
  - ImageResponse (`ogimage/`, Go's internal/ogimage): flexbox layout,
    the Go fonts (vendored, BSD) rasterized with ab_glyph, colours,
    gradients, borders, shadows, opacity, overflow and images;
    unsupported features are listed (KR7131). It writes opaque RGB PNGs
    with the best compression.
  - Page metadata follows the runtime's metadata.ts (krate-bundler
    `metadata.rs`): every key it renders, generateMetadata's parent
    argument, `viewport` exports, the convention images by URL directory
    and the twitter fallback. Build-time exports that call fetch or a
    Node built-in run on Node (`node_eval.rs`), as Go falls back to Node.
  - An installed runtime older than the compiler (0.5.0-rc.21, which
    packages/web pins) gets the client helpers it lacks from
    `runtime_compat.js`, built on what the release exports; Go builds such
    a project too.
- **Exit gate results (2026-12-19):**
  - Plugins: met for every hook. AfterParse: an edited document (a
    plugin rewriting JSX text) reaches the static HTML and the hydrated
    page; a document that is not a program fails the build. The printer
    reprints every page and component of examples and
    packages/components to the same document. An AfterBuild hook reads
    this build's `dist/index.html`, as with Go. Go's JS plugin
    tests pass (11 tests, including the pool leak, traversal and
    catchable-error cases). examples builds `demo/hello`; the plugin
    output matches Go's: the BeforeBuild notice (44 pages), AfterBuild
    stats, banner inside `<main>`, generator meta, CSS, Markdown marker
    on the same 10 pages; the output file set equals Go's minus the two
    Go-component pages. The examples browser test hydrates with the
    plugin running.
  - Check: met for the rules. On examples, the Rust rules over Go's own
    output report Go's 126 findings exactly; over the standalone control
    fixture both report the same 20. On Rust output the findings that
    differ come from page DOM or weight differences: React `useId` ids
    repeated across components (react-demo `radix-P0-0` x3), CSS-signal
    labels whose `for` differs from their radio's `id` (web
    /demos/css-signals: the IR evaluates `const id = useId()` per use),
    and larger JS on web docs pages (the page entry carries the Markdown
    HTML: docs/guides/compatibility 216 KB entry against Go's 18.7 KB).
    All three are Stage 4/6/8 defects found by these gates, not check
    differences.
  - Fix: met. A fixture with every rewrite: identical dry-run report and
    identical files after --apply. On examples both find no fix; Go skips
    3 files its parser rejects, oxc parses them.
  - Deploy: met for netlify, cloudflare, vercel, gh-pages and docker
    (the same `_redirects`, `vercel.json` routes and Dockerfile by
    meaning; the Docker image built from the Rust Dockerfile booted,
    `/healthz` 200). The node target boots (`krate-rs start`: pages, API
    routes, redirects). Met since 2026-12-18 (Stage 9, portable server):
    the serverless function output of
    vercel/netlify/cloudflare for sites with server features, and Go's
    portable Node `server.mjs` (krate-rs refuses those targets with a
    message naming the alternatives).
  - Metadata routes: met. Go's two metadata route tests pass on
    krate-rs (ported with their fixtures). On the fixture app
    sitemap.xml, robots.txt and manifest.webmanifest are byte-identical
    to Go's and the og/twitter head tags are equal; the images are the
    same picture (at most 35 of 2.2M channels differ by more than 8) and
    each is smaller than Go's (11.6 KB against 12.8 KB for the home
    card). A page setting every Metadata key gets Go's head (Go adds its
    build-id meta).
  - packages/web as installed (runtime 0.5.0-rc.21): builds, 145 pages as
    Go; every page loads in Chromium without errors and the context demo
    reacts as in Go's build. Limits of the compatibility helpers:
    adoptRange adopts without a bound at the range end, and
    krateSetOwnerShown records the state without holding back effects.
  - Standalone control, semantic mode (`--semantic`, meaning instead of
    bytes; see scripts/semantic-compare.mjs): Go against krate-rs passes
    12/12 with Rust smaller on every stage. It found that pages loading
    no script kept hydration markers (now dropped).
  - scene3d (done 2026-12-19, `krate-bundler/src/scene3d`): both of Go's
    passes run where the client compiler prepares a project module that
    mentions `@krate/3d` or `@krate/three` (`ClientCompiler::prepare`).
    They work on the oxc AST with semantic symbols (a module const folds
    only where the reference resolves to it, so shadowing is exact rather
    than Go's name-based guess) and edit the source text, keeping every
    line where it was. `@krate/3d`: a fully understood `<Canvas>` becomes
    `<K3dCanvas setup={...}/>` (folded world matrices, instancing,
    effects for reactive props, calibrated lights, controls); the rest
    stays on the runtime path with KR8701; a missing or mismatched
    `filament` package is KR8702. `@krate/three`: static parts become
    `<K3CompiledScene build={...}/>`. `<shaderMaterial>` sources go to
    Filament's matc (`scene3d::matc`: `KRATE_FILAMENT_MATC`, the cached
    `~/.krate/tools/filament/<version>/bin/matc`, else a download by
    `krate_build::filament` unless `KRATE_OFFLINE=1`) into
    `.krate/cache/3d/<version>`; engine files and `.filamat`s publish
    under `/assets/3d` as Go. Modules that mention a 3D package skip the
    module cache (they register assets and warnings while preparing).
    Checks: 52 unit tests (Go's scene3d, three and shader cases, plus
    output parse and line-count checks, matc resolve/compile, runtime
    calibration and color table), the tar extractor test; Go and
    krate-rs on Go's scene3d fixture produce the same setup calls, the
    same asset set and the same custom `.filamat` hash (identical `.mat`
    bytes), one KR8701 on the fallback page; Go's Chromium scenario
    (browser_scene3d.mjs, noshader) passes on krate-rs output: engine
    loads from /assets/3d, renders, picks the sphere, the signal rotates
    it. The real-matc shader page was not run (no matc here).
- **Dependencies added:** `scraper` (already a dev-dependency; now the
  checks' HTML5 parser), `krate-jseval` and `oxc_resolver` in krate-build.
  `ab_glyph` (with `ab_glyph_rasterizer`, `owned_ttf_parser` and
  `ttf-parser`) for ImageResponse text, the four Go fonts (`ogimage/fonts`,
  620 KB) and `oxc_diagnostics` in krate-build; `krate-bundler` in
  krate-cli (inspect).

### Stage 12: Developer Tooling (`migrate`, `jsxedit`, `mcp`, `inspect`, `doctor`) (Partly met: MCP 60 of 64)
- **Crates and layout:** `krate-tools` (`jsxedit/`, `mcp/`, `fix/`),
  `krate-cli` (`mcp`, `explain`, `clean`, `info`, `doctor`, `inspect`,
  `init`).
- **Design:**
  - jsxedit: the oxc AST is turned into an owned JSX index (elements with
    tag, attributes and their value kinds, children, parent, `.map` and
    conditional context, dyn roots, enclosing component; imports; top
    level names) so edits work on byte offsets after the arena is gone.
    Ops splice the source, re-parse after every op and refuse a result
    that does not parse; CRLF files stay CRLF; import merges guard
    against names bound near the element (oxc visitor with Go's scope
    rules) and type-only imports are treated as erased, as in Go;
    extractComponent moves self-contained subtrees with their imports.
  - MCP: JSON-RPC 2.0 over stdio, and over HTTP with `--http` (hyper:
    POST /mcp per message, GET /mcp for the session's SSE notifications,
    DELETE to end a session, /healthz and /metrics, bearer token, host and
    origin checks, the policy's rate limit, 128 sessions with a 30 minute
    TTL; each session runs its own server on a thread). `mcp/catalog.json`
    is Go's full registration (64 tools with schemas and annotations, 5
    resources, 2 templates, 13 prompts with their bodies and argument
    defaults), dumped from Go by a test in a patched copy; Rust applies
    Go's tool profile (core/all), the allowTasks gates and the instructions
    built from them. The protocol layer ports prompts/get (required
    arguments, defaults, `{{name}}` substitution), resources/read and URI
    templates, subscriptions, completions, Go's version negotiation,
    redaction of every frame (secret env values, policy literals, bearer
    and secret pairs), the audit log (`.krate/mcp-audit.jsonl`) and Go's
    reg wrapper (config reload on change, reload warning, root scrubbing).
    The service normalises its config as Go's build.New does (markdown
    root, Tailwind on when imported). The framework docs are embedded at
    build time (`krate-tools/build.rs`, from the synced kratedocs copy).
    Ported tools: 60 of 64. File, search and diagnostics tools
    (list_files, read_file, read_files, search_project,
    explain_diagnostic, apply_safe_fixes, check, get_diagnostics,
    apply_fix, format_file, run_task), JSX tools (jsx_inspect, jsx_edit,
    list_components: Go's jsxedit.Components on the oxc AST, props from
    interfaces, aliases and string unions), edits with one transaction
    and undo (undo, create_file, delete_file, move_file,
    create_component, edit_file, apply_patch, batch_edit, create_page,
    create_content, edit_content), project tools (get_config,
    list_api_routes, list_collections, list_middleware, list_actions,
    get_server_action_by_id, get_project_metadata, env_check,
    bundle_report, compat_check), build and graph tools (list_routes,
    read_page with its `ast`, build, explain, impact, krate://graph),
    history (list_changes, get_history, git_diff), read_content, page
    insight (explain_page, why_hydrated, list_islands, why_in_bundle,
    get_page_metadata, get_rendered_html, render_preview: Go's module
    analysis of tiers, hydration reasons and import chains, and the
    built page read with the checks' HTML5 parser), symbols
    (find_references, workspace_symbols: an incremental index over the
    AST document), quality (audit_page, typecheck, upgrade,
    migrate_nextjs), search_docs (docfind's index ported natively) and
    the browser tools (page_check, browser_eval: Go's Playwright script
    over the project's own install, with a loopback static server).
  - The AST document: `krate_frontend::astdoc` encodes the oxc AST as Go's
    kind-tagged astjson document (Go's node kinds and fields, Go's
    positions: line, UTF-16 column, byte offset; TypeScript erased as Go's
    parser erases it; JSX text decoded and trimmed as Go does). On 346
    files (examples, components, runtime, web, docs theme, templates) the
    documents equal Go's; 11 more files only parse in Rust (decorators,
    TypeScript parameter properties).
    Every write goes through one transaction with backups for undo.
    Intended differences: env_check finds process.env and
    import.meta.env reads on the AST (Go's regex also counted mentions in
    comments and strings); module exports list the exported names where
    Go lists "" for `export { a }` (its NamedExport keys are
    capitalised); search_docs breaks equal RAKE scores by first
    occurrence (docfind's WASM build follows std's hash-map order, keyed
    by allocation addresses on wasm32, which cannot be reproduced);
    typecheck writes the route types with `krate_build::write_route_types`
    (Go's GenerateTypes) instead of compiling; files Go's parser rejects
    (decorators) are analysed and indexed. Dependency lists name the project files the
    compiler read (Go's esbuild metafile adds package.json and package
    entries, and leaves loading.tsx and server-action modules out of
    generateStaticParams pages); hashed script names and sizes differ
    by principle 6; create_page validates content as Go's
    GenerateTypes does but leaves .krate/types to the next build; parse
    refusals list oxc's first error only. Check findings differ where
    the built HTML differs (react-demo useId ids; unlabelled controls
    Go reports on native-context, overlay-control and react-demo).
- **Exit gate results (2026-12-18):**
  - jsx_edit: met. Go's 22 golden edits and 11 error cases pass
    unchanged, plus the inspect test.
  - MCP: met for 60 of 64 tools; not met overall (the four dev server
    tools). The stdio script (`mcpcmp.py`, fresh copies of the input per
    run; build-output fields such as hashed asset names, script sets and
    byte sizes masked where noted, by principle 6) gives:
    - protocol 42/42 (lists, ping, all 13 prompts, every resource and
      template including krate://page's `ast`, subscriptions,
      completions, unknown tool and method); file tools 26/26; project
      tools 10/10; middleware 9/9 on examples and 15/16 on a matcher
      fixture (intended: for `export { GET as PUT }` Rust lists PUT, the
      method the route serves, where Go lists the local name GET).
    - graph 16/18, history 17/17, content 40/41, diagnostics 17/17,
      actions 12/12 + 12/12 (earlier rounds; the differences are listed
      as intended above).
    - page insight 46/46 with build-output fields masked (16/46 raw);
      symbols 20/20 (15/20 on full examples: the five differences all
      come from three decorated files only Rust parses); project
      metadata, env_check, bundle_report and compat_check 12/16 raw
      (fixture directory name, the react-suspense streaming/ssg build
      difference, bundle sizes) and an env fixture 1/1; list_components
      4/4 on examples and 4/4 on packages/components; quality 10/12 (Go's
      fix plan skips the same three decorated files), migrate_nextjs 3/3
      on taxonomy, typecheck 2/2 on a fixture with tsc 5.9 and a tier
      decorator; browser tools 7/7 with ports and timings masked
      (console, failed requests, accessibility tree and evaluation after
      hydration identical).
    - search_docs: reading a page by slug 5/5 (the page text equals
      Go's). On 21 queries, 5 return the same pages in the same order;
      the other 16 differ in the page set (Rust's is mostly a subset):
      docfind keeps the 5 best single words and 3 best word pairs of RAKE,
      many of which tie, and its WASM build breaks the ties by hash-map
      order (see intended differences).
    - Parse error texts come from oxc rather than Go's parser; positions
      agree. The HTTP script gives the same output as Go.
    - Not ported: dev_server_status, get_errors, get_logs and dev_server.
      They need krate-rs dev to write Go's discovery record
      (`.krate/dev-server.json`) and console mirror (`.krate/dev.log`)
      and a `/__krate/state` in Go's DevSnapshot shape; until then they
      return a tool error naming the ported tools. get_project_metadata
      and the browser tools already read the record when one exists.
  - CLI: explain matches Go byte for byte (code forms, unknown codes,
    --json); clean removes the same directories with the same guards;
    info and doctor report the Rust toolchain where Go reported Go (Go
    components are gone; doctor keeps Go's toolchain, src/api/*.go count,
    go.mod version and goext lines for Go API routes, and Go's node
    line); doctor --fix adds generated directories to .gitignore; info,
    doctor, inspect and clean answer --help with Go's text. inspect prints
    Go's site graph: per route its dependencies (the files its build
    read), dependents, params, nearest not-found/error/forbidden/
    unauthorized pages and outputs, the dynamic routes with no page as
    unbuilt, the segment pages and the file index; the text output on
    examples is byte-identical to Go's. The JSON differs where the
    dependency lists do (see the intended differences: Go's esbuild
    metafile adds generated content modules and package files, so Go's
    file index has 883 entries to Rust's 184). init points at
    create-krate-app as Go does (identical output). mcp install writes, merges and guards the
    same client files (claude, cursor, vscode, gemini, opencode, codex
    TOML, windsurf) with Go's statuses and output.
  - migrate: met. `krate-rs migrate` is the Go Next.js migrator ported
    (App and Pages Router conversion, next-auth, contentlayer, fonts,
    public env, build tool checks, library ports, next.config
    translation). A corpus recorded from Go's own tests (196 scans, 154
    tests, `tests/fixtures/migrate-go`) gives Go's results; on the three
    Next apps below the dry-run text, `--json` and the `--apply` tree
    are identical to Go's, and the Vite apps are refused with Go's text.
    The apps were also built with both compilers after migration:

| App | Repo @ SHA | Kind | Go migrate | Go build | Rust build |
| --- | --- | --- | --- | --- | --- |
| taxonomy | github.com/shadcn-ui/taxonomy @ 298a8857c7128a0d121e7f699dfd729f23b3966d | App Router (+pages) | plan 68 files, 24 blockers; applied | exit 1: 10 page errors (contentlayer/generated and other blockers); 9 pages written in place | exit 1: the same contentlayer pages, plus `types` imports (type-only, resolved through baseUrl to a .d.ts) not elided before resolution and an `await` in a generated layout module (bundler findings); nothing published |
| site | github.com/leerob/site @ c9893c6bf4a53d21adf1df5bd4e0ca691a7eafc3 | App Router (Next 16) | plan 21 files, 5 blockers; applied | exit 1: app/n/sitemap.ts reads app/n, which the migration moved | exit 0, 5 pages: metadata routes (sitemap.ts) are not built by Rust yet, so the failing one is skipped |
| hyper-site | github.com/vercel/hyper-site @ fa4fd463de191d17a1f2e72f86c5adc49ad46160 | Pages Router | plan 27 files, 11 blockers; applied | exit 1: 10 pages fail to bundle (the getStaticProps pages and MDX the migration lists as blockers) | exit 1: the same 10 pages; nothing published |
| racing-game | github.com/pmndrs/racing-game @ 7816a5d954b75e6ad853ae4e4f0cbbd628072643 | Vite | refused: not a Next.js project | - | - |
| drawdb | github.com/drawdb-io/drawdb @ 0810a39b25759de124ad552b7fc6d94557323979 | Vite | refused: not a Next.js project | - | - |

- **Dependencies added:** `regex`, `sha2`, `base64` (all already in the
  workspace) for MCP search, hashes and cursors; `oxc_str` for oxc string
  values. For `mcp --http`: `hyper`, `hyper-util`, `http-body-util`,
  `bytes`, `tokio`, `getrandom` and `futures-core`, the versions
  krate-serve already links, so the binary gains no new crate.
  `fancy-regex` (already used by krate-highlight) for the middleware
  matcher's ECMAScript-style patterns. `krate-highlight` (workspace
  crate) so read_content renders Markdown as the build does.
  For the page tools: `scraper`, `ego-tree` and `flate2` (zlib-rs), the
  versions krate-build already links. search_docs embeds docfind's stop
  word list (the SMART list, `mcp/english.stop`); docfind's own crates
  (fst, fsst, postcard, rake) are not taken: the small parts it uses are
  ported. No new crate enters the binary.

- **Remaining for Stages 11 and 12 (in order):**
  1. MCP: the four dev server tools (dev_server_status, get_errors,
     get_logs, dev_server), after krate-rs dev writes Go's discovery
     record and dev log; a release-build speed row for the new tools.
  2. Done (2026-12-19): AfterParse gets the AST document and an edited
     one is printed back (`krate_frontend::astprint`).
  3. Done (2026-12-19): metadata routes (sitemap, robots, manifest,
     opengraph-image, twitter-image, and icon/apple-icon as Next.js) and
     internal/ogimage (Stage 11).
  4. Done (2026-12-18, Stage 9 portable server): serverless deploy
     output and Go's portable Node `server.mjs`.
  5. Done (2026-12-19): scene3d (Stage 11).
  6. Plugins in dev builds. Done (2026-12-19): inspect's
     dependency lists and the info/doctor/inspect/init differences.
     Done (2026-12-22): the remaining commands (next section).
  7. Done (2026-12-18): krate-rs serves server actions, inline ones
     included (was: a Stage 9 gap; the MCP
     action tools list them).
  8. Earlier-stage bugs found by these comparisons (for the other agent):
     React useId on react-demo, css-signals label ids, docs pages
     embedding their Markdown HTML, extra JS on small pages, taxonomy's
     baseUrl type imports and generated-layout `await`, react-suspense
     built as ssg where Go streams, and the examples home page leaving a
     `showIf={false}` button out of the static HTML (Go renders it
     hidden). Binary size is out of scope by decision (2026-12-18).

### The npm wrapper and the scaffolders (TypeScript, not ported)

- `@krate/core` starts the compiler once. The version check compares its
  `package.json` with the platform package's; only `KRATE_BINARY` and source
  builds are still asked with `krate version`.
- The wrapper owns `init` and `create`. Everything else, `krate` without a
  command included, goes to the binary, so its help is the only list of
  commands and has to name both (`packages/core/test/start.test.ts` and
  `scripts/smoke-install.mjs` check it).
- `create-krate-app` and `create-krate-docs` share nine source files, kept
  identical by a test. `scripts/smoke-install.mjs` builds what they scaffold,
  add-ons and Tailwind included, on every system.

### CLI parity (2026-12-22)

`types`, `typecheck`, `upgrade`, `plugin add` and `go:init` exist, and every
command was compared with Go's for flags, exit codes and output.

- One parser: `krate_config::cli::parse_flags` returns every flag, and
  `krate-cli/src/cli.rs` hands commands the flags, the project and its run
  log. Unknown flags and bad values fail for every command, as in Go
  (`krate fix --aply` used to be a dry run).
- Shared code: `Builder::generate_types` (types, typecheck),
  `krate_tools::typecheck` (typecheck, the MCP tool), `upgrade::execute`
  (upgrade, `doctor --fix`), `krate-dev`'s console capture (dev.log and the
  logs of the `logs` config, on Windows through the standard handles).
- Package managers are found on PATH by their file (`npm.cmd` on Windows).
- `upgrade` and the update notice follow the channel of the installed
  prerelease (`versions::Published`); Go asks for `latest` only. The update
  cache keeps `latest` for that tag, since older releases read it, and has the
  other tags under `channels`.
- `krate build` prints the page count and time; the route table is behind
  `--table` (decided 2026-12-22; Go prints it by default). Sizes are kept
  either way. Budget warnings are listed, not only counted. `--no-summary` is
  accepted and does nothing.
- Builds show a progress tree on a terminal (`--simple` turns it off).
  `krate_diag::progress` is a fixed table of atomics the build and the bundler
  report to, `krate-cli/src/tree.rs` renders a snapshot, `display.rs` draws it.
  `krate_diag::term` decides once what the terminal can do, and everything
  prints through `krate_diag::console`; a test in krate-diag rejects a direct
  `println!` or a second terminal check in the crates of a build.
- Every command, the dev server and the overlay show diagnostics through
  `krate_diag::report`. KR1001 to KR1009 are new (syntax, imports, project
  setup); the registry is kept in Rust from now on, and a test holds the codes
  of the last Go release to what they were.
- `krate dev` prints a header and one line per event (`krate_dev::feed`: pure
  functions of their data, tested on their text). Edits have one line with what
  the browser did; pages built again behind it have none. The same event in a
  row changes its line on a terminal. Keys (o, r, c, q, ?) need stdin and stdout
  on a terminal and the foreground; `krate_diag::term` holds the terminal's
  modes and gives them back on every exit, Ctrl+Z and panics included. dev.log
  and the overlay's log panel keep their old lines. Unlike Go, a config that
  does not load leaves the server running with the previous settings.
- On Windows `selfexe.rs` frees the running krate.exe before the package
  manager runs; Go does not, and its upgrade cannot replace itself there.
- On purpose not as Go: prereleases compare as semver (alpha.10 is newer than
  alpha.9), `upgrade` leaves `workspace:`, `link:` and `file:` packages alone,
  `typecheck` also finds tsgo, `types` fails for errors but not warnings, `os`
  in `info` stays Go's name, run logs are named in UTC. `--cpuprofile` and
  `--memprofile` say that they wrote Go profiles and do nothing.
- Go binary plugins are not run (owner's decision): `plugin add` and builds
  say so. Go component declarations are not generated for the same reason.
- Not checked: the examples project does not type-check with either compiler
  (127 errors in its own sources); `packages/web` does.

### Stages 11 and 12: speed (release builds, same input, median of 5)

| Command (input) | Go (ms) | Rust (ms) | Rust / Go |
| --- | ---: | ---: | ---: |
| check (build + gates), examples | 5262.0 | 1362.5 | 0.26 |
| check, standalone fixture | 100.9 | 39.4 | 0.39 |
| fix (dry run), examples | 420.1 | 12.1 | 0.03 |
| fix (dry run), fixture | 60.0 | 5.5 | 0.09 |
| deploy netlify --static-only, fixture | 90.3 | 42.3 | 0.47 |
| deploy docker, fixture | 89.3 | 32.7 | 0.37 |
| explain KR5002 | 49.6 | 4.7 | 0.09 |
| info, examples | 269.7 | 176.3 | 0.65 |
| doctor, examples | 128.1 | 63.6 | 0.50 |
| mcp, 24 requests, examples | 582.2 | 42.3 | 0.07 |

Go is `go build` of packages/compiler with go1.26.1; Rust is `cargo build
--release -p krate-cli` (thin LTO). Each case runs once to warm caches,
then five times; the median wall time is shown. examples is the copy
without the two Go-component pages; the fixture is the standalone
control's quality-check stage; the MCP case sends the 24 requests of the
parity script in one session. `check` includes the build (plugins and
docs included). Every command is faster in Rust.

### Rust API routes (`src/api/*.rs`, new in the Rust version)
- **Crates:** `krate-build::rustapi` (scan, generate, compile),
  `krate-serve::apihost` (supervision and proxy, shared with `goapi`),
  `krate-dev`. The handler crate is `crates/krate-build/src/rustapi/krate`,
  embedded in the binary and written into the project, never published.
- **File conventions** are those of the other languages: `index.rs`,
  `[param]`, `[...rest]`, `[[...rest]]`, nested folders. A file or folder
  whose name starts with `_` is a helper module, reached as `crate::_db` or
  `super::_db`. A route file exports one function per method (`GET`, `HEAD`,
  `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`) or `ANY` for the rest. A file
  that exports none, a private handler, and two files (of any language) that
  serve one route are build errors. Across languages the more specific
  pattern wins; HEAD, OPTIONS and 405 with Allow are answered as for Go.
- **Handlers** take the request or nothing, are async or not (one that is
  not runs on a blocking thread), and return anything that is a response:

  ```rust
  // src/api/users/[id].rs
  use krate::prelude::*;
  use crate::_state::State;

  pub const MAX_DURATION: u64 = 60;

  pub async fn GET(req: Request) -> Result<Json<User>> {
      let id: u64 = req.param("id")?;                    // 400 when not a number
      let user = krate::state::<State>().db.find(id).await?; // 500, logged
      Ok(Json(user.ok_or(Error::not_found("no such user"))?))
  }

  pub async fn PUT(mut req: Request) -> Result<Response> {
      let user: User = req.json().await?;
      krate::revalidate_path("/users").await?;
      Ok(Response::json(&user).status(201).header("x-saved", "1"))
  }
  ```

  `Response::stream` and `Response::events` run a closure that writes to the
  client; it is dropped when the client leaves. `src/api/_state.rs` with
  `pub async fn init() -> krate::Result<State>` makes the shared state, once,
  before the first request.
- **Generated files:** `.krate/rust-api/krate` (the handler crate) and
  `.krate/rust-api/host` (a package with its own `[workspace]`: a library of
  `mod.rs` files that name the route files by relative `#[path]`, and a
  two-line `main.rs`). The sources are never copied, so compiler messages,
  panics and rust-analyzer show the user's files. Dependencies, features,
  patches and profiles of the project's `Cargo.toml` (`src/api/Cargo.toml`,
  else the root's) are merged into the host's manifest; the project's
  `Cargo.lock`, else one embedded in Krate, pins the versions. For
  rust-analyzer the project's own `Cargo.toml` names the generated library
  as its `[lib]` path (`krate doctor --fix` writes one).
- **Process model:** the Go host's. One supervised child on a private Unix
  socket (loopback TCP elsewhere) that answers only requests with a
  per-process secret. The server matches the route and passes its number and
  parameters, so routing exists once; middleware, CORS, body limit, budgets
  and base path are applied in front. A new host starts before the old one
  stops, a crashed one is started again with a growing delay, and it exits
  when its stdin closes, so a killed server leaves no orphan.
- **Caching:** cargo runs on every build with its target directory in
  `.krate/cache/rust-api`; its own fingerprints cover `include_str!`, `env!`
  and path dependencies, which a hash of ours would miss. The executable is
  copied to `.krate/rust-api/{dev,release}/host-<hash>`, so a running host is
  never overwritten (Windows refuses that) and `krate dev` never changes what
  `krate start` runs. `routes.json` beside it names the file.
- **Dev:** the server is ready at once and compiles in the background;
  requests to a Rust route wait for the first host, then the last good one
  serves while a newer one compiles. An edit during a compile stops it and
  starts over. The files cargo reports as inputs are watched.
  Compiles, errors and restarts are events of `krate_dev::feed`. A site can
  take a host's exits and returns as news (`krate_serve::site::HostOutput`), which
  the dev server prints as events; other servers print a line. `krate build`
  shows the compile in the progress tree, and says that a first one takes
  longer where there is no tree.
- **Types in handlers are `pub`:** rustc checks a handler's signature from the
  generated module that registers it. Pulling the files in with `include!`
  would lift that, but breaks `//!` comments and paths in rust-analyzer; the
  error names the type to change instead.
- **Size:** the dev profile has line tables only and no debug info for
  crates. The target directory is emptied once it is over twice its first
  size plus 512 MiB; `krate clean` removes it. A project with "%" in its
  path has it in the user's cache folder: LLVM's linker takes each "%" of an
  output path for a random digit.
- **Shared with Go routes, and changed for them:** a crashed host is started
  again (Go left it down), a rebuild swaps hosts without a gap, connections
  are kept open, the first Go route no longer restarts the dev server, a
  deploy to a static or serverless target names Go routes instead of
  publishing without them, and the Dockerfile has Go's toolchain again.
- **`krate inspect`** has a new `api` list with the routes of every language.
- **Cost and speed (2026-12-22, 12 cores, shared machine under load 24 to
  39, so for comparison only):** one JSON route (563 bytes, a query
  parameter, 20 objects) written alike in each language, behind an optimized
  `krate-rs start` without LTO; autocannon, three interleaved rounds, medians
  of two runs. 64 connections: JavaScript 3,275 and 2,582 requests/s, Go
  10,268 and 12,362, Rust 15,812 and 13,396; p99 47 and 62 ms, 31 and 22 ms,
  19 and 24 ms. One connection, mean latency: 1.00 and 1.23 ms, 0.63 and
  0.74 ms, 0.66 and 0.59 ms: Go and Rust are equal within the noise. A first
  build of that site took 13 s with an empty cargo output, one without
  changes 0.15 s; the output is 95 MB (release) and the host 1.7 MB.
- **Checked by:** `krate-build` (`rustapi`, `it rust_api::`), `krate-serve`
  (`apihost` through `it rust_api::`, which sends the same requests to equal
  routes in JavaScript, Go and Rust), `krate-dev`
  (`it dev::rust_api_routes_compile_beside_the_server`), `krate-cli`
  (`it project_cli::doctor_and_build_help_with_rust_api_routes`) and
  `scripts/rust-site-smoke.mjs`.

### Route params in the browser

Go writes the route pattern into each dynamic page (`#__krate_page`). Here the
page's hydration entry sets `globalThis.__KRATE_ROUTE__`, which the runtime
reads too: the pages of a route share that entry, so their HTML carries
nothing about the route and no param is ever written into a script. The
entry's dispose removes it when the router replaces the page. The server's
render context has the pattern as `route`, next to the request's own `url`.
Layouts get `params` as well (Go gives them none).

A fallback template is built with placeholders. The evaluator notes when a
page does more with one than write it (`examined_stand_in`: comparisons,
lookups, string and number operations), and such a page renders per request;
Go shows what the page made of the placeholder until it hydrates.

### State in the URL

The client router changes only the address for a new hash, and for a new
query of a page the build rendered. The boot script's `data-krate-varies`
says when a document depends on more than its path: `page` (rendered per
request) or `url` (middleware or conditional rules, where the server is
asked and the same page stays). Go always loads the document.

### Dev proxy (`devServer.proxy`)

`krate-dev/src/proxy.rs`, behind the dev site's `intercept`, so the
production server has none of it. As in Go: whole-segment prefixes, longest
first, the path kept below the target's, the browser's Host kept. Beyond Go:
a rule that cannot be used is reported instead of skipped in silence, a 502
says which target failed, and a path that climbs out of its prefix (also
encoded) is a 400.

### Server actions called on the server

A server bundle holds a `"use server"` module as written, plus one call that
marks its functions with their id, URL and `bind` (`krate:server-action`,
`krate_bundler::actions`), so a server component that calls one runs it in the
render. Browser bundles, and the Preact and React islands a server bundle
renders, keep the proxies. The server form of an inline action is the function
itself; its captured values are sealed when a form or a client component reads
the URL, not when it is declared. Go gives server components the proxy.

### Fallback templates: metadata and static hosts

`generateMetadata` of a template (its own or a layout's) runs in the static
evaluator with placeholders, `async` and `await` taken out. When it only writes
its params the tags are in the file (`__KRATE_PARAMURL_` in URLs); when it
examines one, or the evaluator cannot tell, the route renders per request, like
a page that does. For a host that runs no code (`Builder::static_host`: gh-pages,
`--static-only`, `output: "static"`, a platform that cannot run the project) such
a route stays a file and the build warns with its name.

### Active links in the browser

`js/router.js` marks the links of the document when it starts and after a
navigation, and has `mark(el)`, which the runtime's `<Link>` and the islands' one
call for each link they make.

### Live unless shown to be fixed

`krate-renderer/src/client/inert.rs` decides which expressions of a client
module can change. It collects what each binding mentions (its initializer,
later writes, what is stored into it, the arguments its function is called
with) and calls it inert when all of that is; anything it does not know is
live. `inert_exports` gives the same per module, and `krate-bundler/src/inert.rs`
follows the mentions through imports and packages. There is no list of ways to
make a signal, unlike Go's `referencesSignal`; `scan.rs` still finds signals
and creators for what must run once.

`Lower::liveness` has three answers. `State` (state, props, a function of the
component) is derived with the component's render triggers as before; `Unknown`
becomes a binding, and in a declaration or a prop goes through `now`/`nowProp`
of prelude.js, which keep what a call made and read data again; `Fixed` is
written as it is. A call known to create state is never part of a live read.

At build time the getter of every signal notes that it was read
(`PageIr::reads_signals`), so a page that only reads signals of other modules
hydrates. The evaluator has a `globalThis` object, on which `||=` and `??=` make
a missing property; other missing properties are unknown. Go leaves out such
values.

What a module puts into the fixed export of another one (`items.push(reader)`)
is not seen by the modules that show it: they may be compiled first. The module
that does it gets KR8301 with the line when the value reads a signal the
compiler knows (`Inert::hidden`).

### Owners before what they own

`flushEffects` (packages/runtime/src/signal.ts) runs what an effect lives in
before the effect (`settleHosts`): outermost first, the hosts that are queued,
or that become queued once the memos they read are brought up to date
(`settleSources`). The host is the effect or memo whose code was running
when the effect was made, also through `untrack`; `krateHosted` carries it into a
later task (a lazy component, a Suspense fallback, an island, the error page, a
ref). Otherwise the queue order is kept. Until then all conditions went
first (`krateBranchEffect`, now `createEffect`), also ahead of the list that
held them. Go's output had no conditions apart from the list's own effects, so
its rows were behind the list unless it had run for another signal.

Memos are pulled: reading one first settles the memos it read, in order, up to
the first that changed. A memo of a memo is right immediately after a write, and
an effect that reads several of them runs once.

### Stage 13: Native Desktop Runtime (`krate-native`) & Cutover

**Status (2026-12-23):** every command of `krate native` is in Rust, and the platform
packages carry the Rust compiler and four Rust shells, for all seven platforms that Go
had. Native plugins are dropped and the CI budgets are missing. The inventory, the
design and the state of every feature are in `crates/krate-native/DESIGN.md`.
The crates are `krate-native-proto` (wire format, manifest, permissions),
`krate-native-platform` (windows and webviews) and `krate-shell`
(the binary with the TypeScript host, host children and the SDK). The Linux
layer uses GTK 3 and WebKitGTK 4.1, opened at run time, as the Go shell does;
Windows uses WebView2 and macOS WKWebView, both through one tested core. The job
`rust-native` opens real windows on all three systems.

The renderer without a webview (`native.renderer: "native"`, experimental, Linux only) is a
second backend of the shell in crates of its own: `krate-doc`, `krate-script`,
`krate-native-renderer`, `krate-soft` and the program `krate-native-shell`, with forks in
`crates/vendor`. DESIGN.md, section 3, describes it. They are members of the workspace, so a
build of all of it takes Python 3 (Stylo generates code with it) and about 235 more crates;
no other crate depends on them.
- **Design:** the feature table, crate layout and design decisions are in
  [crates/krate-native/DESIGN.md](krate-native/DESIGN.md), which replaces the
  outline below where they differ (GTK 3 with WebKitGTK 4.1 loaded at run time;
  Go host code stays supported, as a child process; Go plugins are dropped).
- **Rust host code** (`crates/krate-native/src/rusthost*`), which Go never had: `.rs` files that the UI
  imports are read with `syn` for the TypeScript types, and compiled into a program next to the shell. Its
  glue names no types, so rustc decides what is right. The program is linked with the crate `krate` that API
  routes use (`krate-build/src/rustapi/krate`, feature `native`), which has the wire format of
  `krate-native-proto` as the same source files. `krate-build/src/cargo` has what both share of running cargo.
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

## Server code in the server's process (2026-12-24)

`ssr.apiRuntime`, `ssr.middlewareRuntime` and `ssr.ssrRuntime` take `"opon"` (old name `"quickjs"`): API routes,
middleware, request-time pages and server actions then run on the Opon engine in `krate dev`, `serve` and `start`.

- **Build** (`krate-bundler`, `embedded.rs`): such modules get bundles of their own that end in `.opon.mjs`, with
  packages inside (`Platform::Embedded`). The ending is what the server goes by. `export const runtime = "nodejs"`
  leaves a file to Node. Imports, globals and decorators the engine cannot run are `KR7160` errors with their place,
  found from the modules that are in the finished bundle. `embedded::BUILTINS` lists the modules of Node there are.
- **Server** (`krate-serve`): `js.rs` sends a request to the sidecar or to the engines, in one form. `core.mjs` is what
  both do with it; `sidecar.mjs` is the host for Node, `embedded/js/host.mjs` the one for an engine.
- **Engines** (`krate-serve`, `embedded/`): a pool, one thread each. A request goes to one without work, else a new one
  starts up to the limit, else they share, as waiting for a fetch should not hold up others and a page that asks its
  own API must not wait for itself. `AsyncLocalStorage` uses the engine's continuation slot, so stores follow
  promises; it is cleared before each step. A watchdog and a memory limit replace an engine.
- **Web APIs**: `krate-webapi` has the scripts and natives the shell of native apps and the server share; the server
  adds streams, crypto, `Buffer` and Node's modules.
- **JIT**: the crate feature is on for the whole CLI. `main` turns it off for `build`, `check`, `deploy` and
  `native build`, unless the user set `OPON_JIT`.
