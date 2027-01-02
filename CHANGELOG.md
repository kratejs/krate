# Changelog

Krate uses [GitHub Releases](https://github.com/kratejs/krate/releases) for the
detailed changelog. This file records the release train at a glance: each release
lists what breaks first, then what is new, fixed and security-relevant. Upgrading
from 0.4? Read [Upgrading](https://kratejs.com/docs/guides/upgrading/#from-04-to-05).

## 0.7.0-beta.2 (2027-01-02)

Pages ship far less JavaScript, many of them without any runtime, and the slower lists of beta 1 are fixed. This is a
prerelease: install it with `npm install @krate/core@beta`, or run `krate upgrade` in a project on beta 1.

### Added

- **Vue and Vite projects.** `krate migrate . --offline` recognises them and lists what there is to port, without writing
  anything. The port itself is by hand: see
  [Migrating from Vite](https://kratejs.com/docs/guides/migrating-from-vite/#vue-projects).

### Changed

- **Pages ship far less JavaScript.** Three things are left out when the build can show that a page does not need them:
  - *The runtime.* Each page gets code that updates its HTML directly when that can do all of it, else a compact runtime
    of half the size or less, else the whole one. Class components, custom elements and islands still need the whole one,
    on their own pages only. Pages with different ones share the state of modules.
  - *Markup that never changes.* Headings, text, fixed links and `<Head>` content of pages and layouts were in the HTML and
    again in the page's script. Now they are only in the HTML.
  - *The client router*, when a site has one page and no code asks for it.

  A page that filters a hundred products loads 18 KiB uncompressed in two requests, HTML included. With beta 1 it was 59 KiB
  in four.
- **The script of CSS scopes is smaller.** A page with an accordion, dialog, menu or other CSS-signal widget got all of the
  inline keyboard and ARIA script, about 12.5 KB. Now it gets the parts its widgets use, minified: about 5 KB for an
  accordion and 6.5 KB for a dialog or a menu, before compression.
- **Smaller form and event code.** Reading `event.currentTarget.value` in a handler no longer brings the code for
  controlled fields, and a site without `onScroll`, `onLoad` or capture handlers leaves those parts out.
- **Faster lists and interactions.** A keyed row that is one element, and a value that shows a text, have no comment nodes
  around them any more. Beta 1 made eight extra nodes for a table row with three values, and sorting, filtering or
  replacing rows was slower than in 0.6. A click that replaces a hundred rows now takes less time than in 0.6.
- **Effects run a frame earlier.** `useEffect` is scheduled with a message, as React does it, not with a timer, so what an
  effect changes after a page has loaded is often on the screen one frame sooner.
- **Faster request-time pages on Node.** `krate deploy --target node` renders a page without waiting for each of its nodes,
  and sends finished HTML in one write with a `Content-Length`. The first requests of a new process were slower than in
  0.6.
- **Smaller output.** Server bundles are minified when the deploy target runs the portable server. Components with
  `useState` no longer bring the code for persisted signals to the browser.

### Fixed

- **Transitions keep what is shown.** An update in `startTransition` that made a part inside `<Suspense>` wait showed the
  fallback. Now the old content stays until the new one is ready, as in React.
- **A controlled dialog gives the page back.** After closing a `Dialog` or `Sheet` with `open` and `onOpenChange`, the rest
  of the page could stay inert and not scroll.
- **Components without markup.** One that returns only a text, its `children` or nothing, such as
  `` ({ n }) => `text ${n}` ``, kept what it showed first when its props changed. The same went for such a function in
  `memo()`.
- A site deployed with `--target node` answered a request for an empty file with an error.
- A build no longer writes `.watch.json` and `.css.json` files next to its server bundles. Nothing read them, and they had
  the paths of the machine that built the site.
- The head of a request-time page was merged in the wrong place when text before `</head>` had letters whose lower case is
  longer, such as "İ".
- **Missing imports.** A page whose lazy import could not be found kept its old output after the file was added. Now it is
  built again.
- **Live text updates.** `krate dev` could fail to scan a page for a changed label when other text in it began with a
  letter outside ASCII.
- **Krate Native.** `krate native init` checks for files in the way before it writes anything, so it can be run again.
  `krate native build` reports an error when the app could not be put together, where it reported success. A product
  named "App" no longer clashes with the `app/` folder.

## 0.7.0-beta.1 (2026-12-30)

The first beta of the Rust compiler: `krate verify` finds responsive layout bugs, two new packages bring unstyled
controls and site search, and moving an app from Next.js can be checked and undone. This is a prerelease: install it with
`npm install @krate/core@beta`. A project on an alpha moves to the beta by naming the version:
`krate upgrade 0.7.0-beta.1`.

### Added

- **`krate verify`** checks built pages or a running local site at several screen sizes in your project's Playwright, and
  reports a page that scrolls sideways only when a second visit shows it too. `krate.verify.json` adds your own centring
  checks and interaction states. Agents have the same over MCP with `verify_layout`, `page_vision` and `verify_recheck`.
  See the [CLI guide](https://kratejs.com/docs/cli/#krate-verify).
- **`@krate/primitives`**: unstyled, accessible controls with keyboard navigation, focus handling and portals. The styled
  ones of `@krate/components` are built on them.
- **`@krate/search`**: search for public pages, and a server handler for results that depend on who asks.
  `@krate/components/search` has a Ctrl+K command palette for it. See
  [Search](https://kratejs.com/docs/features/search/).
- **Native renderer** (experimental). A Krate Native app can draw its pages without a webview, with `native.renderer:
  "native"`. It is off by default, and pages can look or behave differently in it. Windows x64 can present them through
  the GPU with `rendererWindow: "gpui"`. See [Native renderer](https://kratejs.com/docs/native/renderer/).
- **`krate migrate`.** `--install` installs what the migrated app needs, `--diff` shows a dry run as a patch,
  `krate migrate verify` checks the result, also in a browser, and `krate migrate rollback --latest` undoes it, lockfiles
  included. What is left to do by hand is listed with its file and line.

### Changed

- **Smaller, faster runtime.** Signals, effects and memos take about 40 to 55% less memory in our benchmarks, and the
  runtime starts faster.
- **kratejs.com** is the new address of the site and the docs.

### Fixed

- **First paint under a provider.** A page in a layout that wraps `{children}` in a provider of an npm package (every
  Next.js `_app` with providers) had no content in its HTML, and the build did not say so. The page, its title and its
  islands are now rendered at build time and hydrated in place. When a prop of the provider is not known at build time,
  the build warns with `KR8008`.
- **Islands with stylesheets.** One island that imported a CSS module took the HTML of all islands on static pages away.
- **Client components over packages.** A `"use client"` component whose own imports need Preact was rendered as other
  islands than the browser mounts, which threw its HTML away.
- **`next/router` after a migration.** `useRouter()` of the generated helper has its values when a static page is built.
  Run `krate migrate nextjs` again, or copy the new `src/migrated/next-router.ts`, in a migrated project.
- **Route in islands.** `krateCurrentRoute()` in an island gave the first page's path in the HTML of every page.
- **`classnames`.** Its calls are folded at build time, as those of `clsx` are.
- **Data missing from the HTML.** Values read from an imported file could be missing from a page's HTML, all of them, when
  code near it formatted a number or a date, added up a total, named the data in a type (`typeof posts`) or drew on a
  canvas after load. The build now sees that none of these change the data.

## 0.7.0-alpha.8 (2026-12-26)

A security fix for pages cached with `revalidate`, API routes on scriptc, and fixes for what 0.7.0-alpha.7 did worse than
0.5 in a large app: blank pages, dead table rows, open menus and a late first paint.

### Security

- **Cached pages.** `krate start` could show one visitor's content to others: a page with `revalidate` was cached when a
  part inside `<Suspense>` read `cookies()` or `headers()` after the rest of the page was done. Such a page is now
  rendered for each visitor. Only the 0.7 alphas had this, and only with `krate start` and `krate serve`.

### Added

- **API routes on scriptc** (experimental) are back: with `ssr.apiRuntime: "scriptc"`, `krate build` compiles the
  TypeScript routes that [scriptc](https://scriptc.dev) accepts into one native server. The others run on Node, with a
  warning that says why. The 0.7 alphas read the setting and ran every route on Node.
- **Docs for 0.7.** The docs describe the Rust compiler, with a guide for
  [upgrading from 0.6](https://kratejs.com/docs/guides/upgrading/#from-06-to-07). Every README is new.

### Changed

- **Settings that did nothing.** The build warns about `ssr.rendererPort` and `ssr.nodeHeapLimit`: 0.7 does not use them.
- **Error codes.** The explanations of codes about Go components and native plugins say what 0.7 does.
- **Less JavaScript.** A component of a `"use client"` file that only draws elements (no state, hooks, handlers,
  components or browser globals) is markup when a server component renders it, and sends no code to the browser.

### Fixed

- **Query strings.** A page with `revalidate` that reads `searchParams` or `useSearchParams()` is rendered per request, as
  in Next.js. Everyone got the page of the first visitor's query.
- **Tags in Suspense.** `revalidateTag` also reaches data that a `<Suspense>` part of a cached page fetched late.
- **Navigation.** A link to a page with another layout no longer blanks the site with a `NotFoundError` from
  `insertBefore`. The title of the new page is announced to screen readers again.
- **Tables.** Client components in a table that a server component renders work again. Their rows showed twice, did not
  react and kept old content.
- **Menus.** A Radix menu closes when you follow a `<Link>` in it: `Link` passes on the `ref` it gets.
- **First paint.** Large pages paint sooner: only the first six modules are preloaded in the head, so they no longer hold
  back the stylesheets. Over HTTP/2 the first modules are not downloaded twice.
- **Fonts.** Pages preload their web fonts again, and an `@font-face` without a `font-display` gets `swap`. The 0.7 alphas
  ignored the [`fonts` config](https://kratejs.com/docs/reference/config/#fonts). A font your own `<Head>` preloads gets
  no second link, and `preloadLimit` counts the fonts of a page, not of each stylesheet.
- **Error pages.** Each route group can have its own `error.tsx`, `404.tsx` or other status page.
- **Hydration.** `useSyncExternalStore` uses its server snapshot on the server and for the first render, as React does.
- **`krate dev`.** An edit that lands while a not-found page is made no longer answers with a bare "404 page not found",
  and pages built by `--eager` stay when the system tells late of files that did not change, as macOS does.
- **Mac disk images.** Packaging an app as a `.dmg` no longer fails now and then with "No space left on device".

## 0.7.0-alpha.7 (2026-12-25)

A new JavaScript engine, Opon, for builds and native apps, which can also run server code without Node. This is a
prerelease: install it with `npm install @krate/core@alpha`.

### Added

- The server can run JavaScript API routes, middleware, pages rendered per request and server actions in its own
  process, on Krate's engine Opon: set `ssr.apiRuntime`, `ssr.middlewareRuntime` and `ssr.ssrRuntime` to `"opon"`. The
  machine then needs no Node, Bun or Deno. `Intl` has the data of common locales. Packages are bundled, and what
  needs Node is a build error with its place; `export const runtime = "nodejs"` in a file leaves it to Node, which
  starts only then. Node stays the default. See
  [API routes](https://kratejs.com/docs/features/api-routes/#running-routes-inside-the-server-opon).

### Changed

- `"quickjs"` as `ssr.apiRuntime`, `ssr.middlewareRuntime` or `ssr.ssrRuntime` is the old name of `"opon"` and now does
  what it says. The 0.7 alphas read it and used Node.
- An unknown `ssr.middlewareRuntime` or `ssr.ssrRuntime` is a config error, as one of `ssr.apiRuntime` was.
- [Opon](https://github.com/kratejs/opon), a JavaScript engine in Rust, takes the place of QuickJS: for config files,
  plugins, custom checks and `generateStaticParams`, and for the TypeScript host code of native apps, where it compiles
  hot code to machine code. JavaScript runs faster in both. `native.host.runtime` calls it `"opon"`; `"quickjs"`
  stays valid.
- Standard (TC39) decorators work in config files and plugins, exported classes included.

### Fixed

- An MDX expression without its closing brace is reported at its own line and column again, not at the start of the
  document.
- `--port 0` no longer gives a port that browsers refuse to open, such as 10080.

## 0.7.0-alpha.6 (2026-12-24)

Faster rebuilds in `krate dev`, and fixes for visual editors and other tools that work on a site while it runs. This is
a prerelease: install it with `npm install @krate/core@alpha`.

### Changed

- `krate dev` builds a page faster after an edit: it bundles and renders again only what the edit changed.

### Fixed

- `krate dev` writes source locations again (`devServer.sourceLocations`, `KRATE_DEV_SOURCE_LOCATIONS=1`): the 0.7
  alphas read the option and marked nothing. Pages rendered per request now have them too, except `data-krate-comp`.
- A build stages its output in `.krate/` instead of `.dist.next-*` in the project directory, so the git work tree
  stays clean while it runs.
- `krate dev`: an open tab still hears of build errors after a page was added or removed, and an event stream without
  a page (a tool that shows several) hears of those of every page.
- `krate dev` no longer misses a page that is saved while an edit to another file is being built: it went on serving the
  old page, without an error, until the next save.
- `krate dev` finds files that are added or removed without a restart: a page that imported a file before it was there
  kept failing once it was, and an import went on resolving to the file it had resolved to first.

## 0.7.0-alpha.5 (2026-12-23)

Host code of native apps in Rust, helpers for tests and new projects, and fixes for slow machines. This is a
prerelease: install it with `npm install @krate/core@alpha`. Native apps made with an earlier version add
`"rootDirs": [".", ".krate/native/types"]` to `compilerOptions` of their `tsconfig.json`, so that the editor finds the
types of Go and Rust host code.

### Added

- Krate Native: host code in Rust. The UI imports functions, streams and signals of a `.rs` file, with types for
  the editor, crates from the project's `Cargo.toml` and the native API as `krate::sdk`
  ([Rust host code](https://kratejs.com/docs/native/rust-host/)). `krate native init --rust` makes a starter app.
- `@krate/tsconfig` and `@krate/eslint-plugin`: shared TypeScript settings, and rules for common signal mistakes.
- `create-krate-app --ci` adds a GitHub Actions workflow. Both scaffolders check the Node version first.
- Components: `EmptyState` and `CopyButton`.
- `mockRouter` in `@krate/runtime/testing`, for components that use the router.
- A Playwright fixture in `@krate/core` that builds, serves and stops the app.
- Port 0 takes any free port and prints it: `--port 0`, and `PORT=0` for `krate start` and the deployed `server.mjs`.

### Changed

- A folder named `lib` or `main` in `src/api`, and a `Cargo.toml` with its own `tokio` features, no longer break
  Rust API routes. `krate native build` goes on after a build whose host code did not compile.
- `Error::new` of Rust API routes also takes a code, such as `Error::new("quota", "...")`, besides a status.

### Fixed

- `krate build` refuses marks for the host code of native apps (`KR7173`) instead of ignoring them.
- A more specific prerendered page beats a server-rendered catch-all route. A page that a catch-all listed does not
  hide a more specific route on a deployed server either.
- `useActionState` with an inline action keeps the captured values in a form posted without JavaScript.
- A hash link moves focus to its target.
- `onClose` and `onCancel` are typed on `<dialog>`.
- Rows that leave a keyed list no longer stay in memory.
- `krate dev`: Ctrl+C or SIGTERM right after the start or during a restart was lost, and Ctrl+Z right after the
  start left the shell a terminal that does not show what is typed. A config that broke while the server started
  ended it instead of being reported.
- The first visitor of a slow machine waits for the renderer as long as it may take to start, not 15 seconds, and
  that wait is no longer part of an API route's `maxDuration`.
- Native apps on Windows keep a cookie that a remote page set right before its window was released and shown again.
- Native apps on Linux run a script that is sent to a window while its page is still coming back.
- Native apps on Windows: the zoom of a window, and a search in it, right after it was opened were refused.

## 0.7.0-alpha.4 (2026-12-23)

The compiler, the servers and Krate Native are written in Rust. This is a prerelease: install it with
`npm install @krate/core@alpha`. Upgrade from alpha.3: `krate dev` and builds fail on Windows, and some values
on a page stay at their first value.

### Changed

- A dynamic page that looks up or transforms its param is rendered per request for URLs the build did not list,
  so it needs Node or a platform function. On static targets the page stays a file, with a warning.
- A page rendered per request that reaches server code and has no state, effects or handlers is a server
  component, `async` or not.
- Browser code that uses a Node built-in stops the build (`KR8009`). Server modules no longer end up in browser
  code because a barrel file names them.
- `krate build` prints the size table with `--table` only.
- Native plugins of Krate Native are gone, as Go components and Go plugins are. Go host code runs as a program of
  its own; apps with only Go host code are about 12 MB.

### Added

- Krate Native in Rust: `krate native init`, `dev`, `build`, `test`, `build --release`, `package`, `sign`,
  `notarize`, `keygen`, `rollout`, `patch`, `doctor` and `profile`, on Linux, macOS and Windows.
- API routes in Rust, `src/api/*.rs`, next to TypeScript and Go.
- Components: sidebar, command dialog, file upload, multi-select, number field, virtual list, `confirm()`, theme
  toggle, form error summary; toasts with actions and `toast.promise()`.
- `create-krate-app` has `--template dashboard`, `--tailwind`, `--with auth,drizzle,vitest` and `add`.
- `createResource` has shared keys, retries, refetching and optimistic updates. Server components call server
  functions directly.
- `krate types`, `typecheck`, `upgrade`, `plugin add` and `go:init`; `devServer.proxy`; `?raw` and `?url` imports.
- Builds show a progress tree, and errors a code frame, a hint and a link. `--simple`, pipes and CI get plain lines.
- Guides: moving a Vite React app to Krate, and recipes.

### Fixed

- An expression on a page is live unless the compiler can show that it never changes. Signals from helpers,
  objects, pairs and other modules used to stay at their first value.
- When state changes, what contains an effect updates before it: rows and conditions that are about to go do not
  run again.
- `error.tsx` catches errors thrown in the browser, and always has its `error` and a working `reset`.
- Icons, client components and installed packages in async pages; links under a base path; state that a new prop
  reset; form actions in `<Form>`.
- `krate dev` on Windows, also for URLs with characters that Windows has no file names for.
- `krate dev` could answer the first page that renders per request without its content when a file changed at that
  moment, most often on macOS right after the start.
- `krate` starts without a warning of the system's loader on Debian 12 and Ubuntu 22.04.
- The node server listens on localhost in a container. A request right after a crash of an API host waits for the
  next one.

## 0.6.0 (2026-12-15)

### Deprecated

- **Go plugins** (`runtime: "go"`, HashiCorp `go-plugin`, `packages/compiler/pluginsdk`, and `defineGoPlugin`) are
  deprecated and will be removed in a future release. Use JavaScript/TypeScript plugins (`definePlugin` /
  `definePluginHooks`) instead.
- **Go components** (`go.componentDirs` / `*.server.go` / `*.go` components) are deprecated and will be removed in
  a future release. Use TSX Server Components or React components instead. Go API routes remain supported.

### Added

- An agent eval in `packages/benchmark/agent-eval`: 30 framework-neutral web tasks graded by behaviour (build,
  serve, Playwright and HTTP checks), run with Claude Code and Codex against a Krate app (AGENTS.md and MCP
  server) and a Next.js 16 app (its own AGENTS.md, bundled docs and `next-devtools-mcp`). The results table is
  published as the Agent eval guide, generated from `packages/web/src/data/agent-eval.json`.
- `@krate/docs`, a separate optional package that ships the framework docs as Markdown (the same pages the
  compiler embeds) with an `INDEX.md` and an `llms.txt`, so coding agents without the MCP server can read
  current docs from `node_modules/@krate/docs`. No scaffold depends on it; the scaffolded `AGENTS.md` files
  point at it. It is generated at release time and joins the release list. kratejs.com now publishes
  `/llms.txt` and `/llms-full.txt` for the docs.
- `krate mcp install --client` takes a name, a comma list or `all`, and supports Gemini CLI
  (`.gemini/settings.json`), opencode (`opencode.json`), OpenAI Codex CLI (`.codex/config.toml`) and Windsurf
  (`~/.codeium/windsurf/mcp_config.json`, user-level, only when named). Defaults stay Claude Code, Cursor and
  VS Code. Existing files are merged without touching other entries; a TOML or JSON file that cannot be merged
  safely is left alone and the snippet to add is printed. `--allow-tasks` applies to every format.
- The `migrate_nextjs` MCP tool returns the migration preflight (`preflight` and `preflightText`), and it is
  listed automatically, with a line in the server instructions, when the project has `next.config.*` or a
  `next` dependency. Other projects keep it outside the core profile.

- `create-krate-app` has two templates. `react` (the default) uses `useState`, `className` and `onClick`, and
  ships `@types/react` plus the `@krate/runtime/react-types` bridge, so `npm run typecheck` passes on a fresh
  scaffold. `krate` keeps the signals starter (`createSignal`, `class`). Choose with `--template react|krate`
  (`-t`), also through `krate init`; an interactive terminal is asked, and without one the default is `react`.

### Changed

- The published framework benchmark is rerun with Next.js 16 (Turbopack, the default bundler). Its headline
  JavaScript figure is now "JS loaded by the page": the JavaScript a cold load of the counter page downloads in
  headless Chromium, gzipped. The old "client JS" column, which counted every emitted file, stays as "emitted
  client JS". API throughput rows now state their process counts: Krate TS on node is reported with one worker
  (the default) and with eight, Next.js is one `next start` process, and a Go API route through `krate serve` is
  reported next to the direct sidecar row. The homepage and docs use the new figures.

## 0.5.1 (2026-12-12)

### Fixed

- A component held in a parameter or local named like a built-in tag (`Icon`, `Image`, `Link`, `Head`,
  `Script`, `Style`, `Suspense`, `SyntaxHighlight`) renders again in pages rendered per request and in client
  components. Since 0.5.0-rc.21, `function Row({ icon: Icon }) { return <Icon /> }` compiled `<Icon />` to the
  built-in tag and left an empty `<span>` (or nothing) without a diagnostic. Tags now resolve in the scope they
  are written in, so a module can also bind such a name in one component and use the built-in tag in another.
- Krate Native: `krate native` no longer crashes or hangs while it reads Go host code when the installed Go is
  newer than the one Krate was built with (#137).

## 0.5.0 (2026-12-11)

### Highlights

Krate 0.5 turns the 0.4 static compiler into a framework for existing React and Next.js code: write React
and Next.js, ship no React. It is static-first, not static-only: pages prerender by default, and any route can
switch to SSR, ISR, streaming SSR or partial prerendering (PPR).

- **Next.js migration.** `krate migrate nextjs` maps App Router routing, server components, client
  boundaries, caching and revalidation, `next.config`, fonts and next-auth to Krate (since 0.5.0-alpha.4;
  [guide](https://kratejs.com/docs/guides/migrating-from-nextjs/)).
- **React libraries work.** Compiled React packages run as Preact islands, with React SSR, hooks of npm
  React libraries, CSS-in-JS and Radix/shadcn primitives; a browser differential suite runs against React 19
  ([compatibility](https://kratejs.com/docs/guides/react-compatibility/)).
- **Server features.** Server actions with React 19 action hooks, async pages and layouts, ISR and
  `revalidatePath`/`revalidateTag`, per-route SSR and streaming, middleware, `after()`, and shared caches such
  as Redis ([server actions](https://kratejs.com/docs/guides/server-actions/),
  [caching](https://kratejs.com/docs/guides/caching-and-revalidation/)).
- **Smaller client JavaScript.** Production builds ship only the runtime features a site references and no
  runtime chunk on static-only pages. The SPA router is its own chunk that loads once the page has settled,
  so the runtime a counter page loads before hydrating went from 21 KB to 12 KB gzipped (about 22 KB in all
  once the router arrives).
- **Stricter, clearer builds.** Stable `KRxxxx` diagnostic codes, `krate explain <code>`, and errors with a
  file and a fix for output that used to ship broken
  ([diagnostics](https://kratejs.com/docs/reference/diagnostics/)).
- **Tailwind v4 output.** oklch palette, v4 scale names, Preflight on by default and layered CSS.
- **New packages.** `@krate/auth` (NextAuth-style, from the `auth` config key),
  `@krate/motion` (Framer Motion API,
  [docs](https://kratejs.com/docs/features/motion/)), `@krate/scroll` (Lenis API,
  [docs](https://kratejs.com/docs/features/smooth-scroll/)) and `@krate/three` with drei.
- **Deploy targets.** `krate deploy` adds a portable server handler for Node, Vercel, Netlify and
  Cloudflare, a multi-stage Docker target, and `krate build` prints a per-route gzip size table
  ([deployment](https://kratejs.com/docs/guides/deployment/)).
- **Tooling for agents and editors.** `krate mcp` with a core profile of 50 tools and
  `krate mcp install` for project configs ([MCP](https://kratejs.com/docs/features/mcp/)), `krate typecheck`,
  `krate fix`, `krate upgrade`, `krate doctor --fix` and `@krate/ts-plugin`.
- **Krate Native (experimental).** `krate native` builds desktop apps from the same pages, with host code in
  Go or TypeScript, an SDK, and packaging and signing ([docs](https://kratejs.com/docs/native/)). It is
  experimental and its API can change.

Upgrading from 0.4: see the Breaking list below and
[From 0.4 to 0.5](https://kratejs.com/docs/guides/upgrading/#from-04-to-05).

### Compiler

- New apps scaffolded by `create-krate-app` ship a `.mcp.json` that starts `krate mcp` with
  `--allow-tasks typecheck`, so agents get the MCP `typecheck` tool from the first session, and
  `krate mcp install --allow-tasks <list>` writes the same opt-in into the client configs of existing projects.
- Production `krate build` prints a one-time `KR7161` warning when `ssr.apiRuntime` is unset, at least one
  JS/TS API route runs on the embedded QuickJS runtime, `node` or `bun` is on `PATH`, and the deploy target
  uses `krate serve` (or `docker`), pointing to `ssr.apiRuntime: "node"` / `"bun"` for higher throughput or
  `"quickjs"` to silence it.
- TypeScript sources are parsed once. Krate's parser reads `.ts`/`.tsx` directly, including enums,
  namespaces, constructor parameter properties, `export =` and `import x = require()`, and esbuild strips a
  file first only when it has to: decorators, environment substitution, `useDefineForClassFields: false`, a
  few rare forms, or a syntax error. Parsing this repository's sources is about four times faster; whole
  build times barely change, since parsing is a small part of them. Positions in diagnostics and source maps
  of TypeScript files are now exact. Unminified output of a TypeScript file keeps number literals as written
  (`2000`, not `2e3`). As in `.jsx` files, esbuild no longer evaluates expressions such as `1 === 1` or
  `!0` first, or removes code behind a literal `false`; string literals joined by `+` and `import()`
  specifiers are still rewritten the way esbuild does.
- The SPA router is a chunk of its own (`chunks/router.<hash>.js`). The runtime chunk that every interactive
  page loads before it hydrates is about 44% smaller (a counter page: 21 KB to 12 KB gzipped); the router,
  about 11 KB gzipped, loads when the page has settled or at the first pointer, touch, key or focus event.
  Until it has, a link click is a normal page load and calls that need the router wait for it. A site
  downloads about 2 KB gzipped more in total. Pages with client islands, HTML rendered per request, or client
  code the build cannot read keep the router in the runtime chunk, and so do dev builds, native builds and
  `spa: false` sites.
- Production builds drop router code the site cannot reach: the intercepting-route code when no page has an
  intercepting slot, and the View Transitions code when `viewTransitions` is off. A site with neither
  ships about 1.4 kB less gzipped runtime. A build that cannot see all client code (islands, pages rendered
  per request, `clientRuntime.exports`) keeps all of it, and so do dev builds.
- `krate migrate nextjs` prints a `Preflight` summary at the top of dry-run output (route auto percentage, planned file create/overwrite counts, and manual items split into blockers vs advisory and ranked by affected files) and includes it under `preflight` in `--json` and `--report` output.
- Fixed: return types such as `(): (() => void) =>`, type predicates on arrows inside a conditional,
  `x! / 2`, JSX type arguments before attributes, and named imports of string names (`import { "a-b" as c }`).
- Fixed: what the page script declares once (a module's top-level `let`/`var` state and, since 0.5.0-rc.19,
  the functions that read it) is declared with everything it reaches, in the order the initializers run. In
  rc.19 a top-level `const` read by such a function could be declared after the initializer that calls it
  (`const store = make()` saw an undefined `EMPTY` inside `make`), or only inside the component scopes,
  where a component rendered by that function could not see it (`ReferenceError`). Either left the page
  empty. A `let` initialized by a call (`let total = compute()`) was declared without the function it calls,
  in earlier versions too.

### Docs and scaffolds

- The benchmarks table names the runtime on every Krate TypeScript API row (`Krate - TS API route (node)`, `Krate - TS API route (QuickJS, embedded default)`), lists Krate's rows first, and notes that self-hosted servers with Node or Bun should set `ssr.apiRuntime: "node"`.
- The README, the site landing page and the `@krate/core` description lead with "Write React and Next.js. Ship no React." and describe Krate as static-first, not static-only: pages prerender by default and any route can switch to SSR, ISR, streaming SSR or partial prerendering.
- `@krate/base-docs-theme` headers stay one row on narrow screens. Docs pages (1023px and narrower) drop the sticky "On this page" bar: the page contents move to a collapsible section at the top of the menu drawer, and search and menu sit right-aligned as matching outlined 44px buttons. `SiteHeader` collapses its nav and social links into a menu sheet below 1100px, opened by a new menu button beside search and the theme toggle (`shell.css`, imported by the shell). Anchored headings land just under the header instead of twice its height below it.
- `create-krate-app` and `create-krate-docs` scaffold a `CLAUDE.md` that imports `AGENTS.md`, so Claude Code picks up the same guidance.

### Smaller client JavaScript

- A component's props are no longer all shipped to the browser because of a helper nothing calls. A
  declaration the page script leaves out (an unused local function with its own `props` parameter, for
  example) counted as reading every prop, so the whole registration stayed in every page that rendered
  the component. On Krate's own docs site this was the layout's navigation tree on each docs page:
  those pages load about 2.5 kB less gzipped, and a visit to 15 of them about 36 kB less.
- Production page scripts call the runtime entry points directly instead of testing for each one
  first, when the installed `@krate/runtime` exports them all. Dev builds and older runtime packages
  keep the tests.

### Types

- `@krate/runtime/react-types` also sets `JSX.ElementType` (components returning `ReactNode` are valid tags) and widens handler, `ref`, `style` and `dangerouslySetInnerHTML` props to React's types, so a migrated shadcn-style app type-checks. `<form action>` and `<button formAction>` accept a server action function. `Link` accepts `passHref`; `cookies().set` accepts a lowercase `sameSite`.

### Motion

- `@krate/motion`: animations with the Framer Motion (`motion/react`) API, written for Krate's signals:
  `motion.<tag>` for every HTML and SVG element, variants with staggered children, tween/spring/inertia
  transitions, gestures (`whileHover`, `whileTap`, `whileInView`, ...), drag, layout and `layoutId`
  animations, `AnimatePresence` (sync, wait, popLayout), `MotionConfig`, `LayoutGroup`, `LazyMotion`,
  `Reorder`, the hooks and `animate()` with timelines. The compiler turns each motion element into a plain
  element: its static HTML is the initial state and its props re-animate when the signals they read change,
  with motion values writing to the element on one batched frame loop. Opacity, transform, filter and
  clip-path run on the Web Animations API (springs as `linear()` easings). Drag, layout and gesture code
  ships only with the elements that use it. In a `"use client"` component the build resolves it to a Preact
  island build with the same API. `krate migrate nextjs` moves `framer-motion` and `motion` imports to it.
  See docs/features/motion.
- Runtime: `krateSetExitHook` lets an animation library keep an element that a conditional or a list
  removes until its exit animation has run.
- Compiler: a namespace a package re-exports (`export * as ui from "./tags"`) resolves for member tags in
  list rows the browser renders; `untrack(() => expr)` is the value of `expr` in the static HTML; list rows
  rendered in the browser see providers whose value is a build-time constant; context values no longer
  reach a component's rest props.

### Krate Native

- The first `krate native dev` or `krate native build` of an app with Go host code now shows progress
  instead of looking hung. Krate checks cheaply, before the first go command, whether the Go toolchain
  named by `go.mod` has to be downloaded and whether the app's Go modules are missing from the module
  cache, and runs those as visible steps ("Downloading Go 1.26.1 (first run only)", "Go modules"). The
  first compile of the Go host and its dependencies prints a phase line, then an elapsed timer and a
  package count on a terminal, or a plain `still compiling the Go host, 45s` line every 15 seconds when
  output is piped (pnpm on Windows), with no ANSI sequences. `--verbose` streams the go commands.
  Failures show the go command that failed and its full output, and a missing `go` now points to
  https://go.dev/doc/install.
- The app icon (`native.icons`) now shows on the app's windows. Windows registered the window class
  without an icon, so the title bar, the taskbar button and Alt+Tab showed the generic one even in a
  release build that embeds the icon resource; and `krate native dev` never gave the icon to the shell
  on any OS. The build now writes a 256 pixel `icon.png` to the app directory (app.json `icon`, a
  relative path checked to stay inside it), and the shell uses it: on Windows the class icon comes from
  the executable's icon resource at the system icon sizes, or from the PNG when there is none; on Linux
  it is the default icon of every GTK window (X11); on macOS it becomes the dock icon unless the app
  runs from a bundle with an icon of its own.
- Windows: a maximized window with `titleBar: "hidden"` or `"none"` showed the system caption (icon,
  title and buttons) above the page, because the client area kept the caption inset the default
  frame calculation adds. Maximized, only the resize frame that hangs off the screen is left out now.
- Windows: `chrome:titleBarOverlay` is no longer reported as supported. With `titleBar: "hidden"` DWM
  draws the caption buttons in the frame under the client area, and the webviews, which are child windows,
  cover them and take their clicks, so the buttons were invisible and could not be clicked. Apps draw
  their own buttons and call `minimize()`, `toggleMaximize()` and `close()`; `setTitleBarOverlay` still
  sets the caption colors and the frame height. The docs no longer promise the system buttons on Windows.
- Windows: the gaps between the views of a window, and the window behind them, were white
  (`COLOR_WINDOW`) in a dark app, including the gap under a custom title bar view. The window now paints
  its own background and a thin, low-contrast line in each divider in colors that follow its effective
  theme (the system's, or one forced with `setTheme`), and changes with it. The webviews' default
  background follows the theme too (dark in dark mode; glass windows stay transparent), so a resize no
  longer flashes white before the page repaints.
- Windows: dragging a divider and resizing a window with several views are smoother. A layout pass only
  calls `put_Bounds` on the webviews whose rectangle changed (a drag of one divider used to resize every
  view, each a page relayout), repaints the divider gaps only when they moved and paints the moved line in
  the same frame, and the window class no longer erases the whole client area to white on every size
  change (`CS_HREDRAW`/`CS_VREDRAW` and the class brush are gone; `WM_ERASEBKGND` is a no-op).
- Views: fixed-size panes. `pane(view, { height: 40 })` in a vertical split (or `width` in a horizontal
  one) keeps that pane at exactly that many CSS pixels when the window resizes, with no divider to drag
  and no gap next to it; the other half takes the rest. An app with a custom title bar view no longer has
  to re-set the split ratio from the page on every resize. `setLayout` rejects a size that does not match
  the split's direction or a split with two fixed halves. Linux uses a `GtkBox` for such a split, macOS a
  view with Auto Layout constraints, Windows the shared layout arithmetic. `examples/native-views` has a
  fixed toolbar, checked by the views end-to-end test.
- Migration guides: Migrating from Electron and Migrating from Tauri (docs native/from-electron and
  native/from-tauri) with concept maps, full API tables, security, packaging, update, testing and
  debugging comparisons, and an honest list of what has no equivalent. `examples/native-from-electron`
  holds a small Electron app (`electron/`, pinned versions) and its port to Krate Native, with a
  `krate native test` suite that runs through the real shell. A real find while
  porting: a host signal reads `undefined` in the page until the host pushes its first value, so a page
  that reads `settings().theme` throws; the guide shows the guard.
- Accessibility of the shell's own UI, checked through AT-SPI (Linux, GUI tests), NSAccessibility and AX
  (macOS) and UI Automation (Windows). Fixed: offscreen windows are hidden from assistive technology
  (Linux, macOS); message dialog titles reach the accessible name (Linux); split-pane dividers and panes
  are named (Linux); tray, notification action and thumbnail button names are never empty; macOS menu bar
  items carry their title, the status button has a label and alerts honor `default`; Windows message boxes
  name which button means what, honor `default` and fall back to the app name as title; drag regions no
  longer turn presses on ARIA widgets and focusable elements into window moves. See docs/native/accessibility
  and packages/native/ACCESSIBILITY.md.
- Benchmarks of Krate Native against Electron and Tauri v2 on the same small app (cold start to first
  contentful paint, idle memory over the whole process tree, installer and on-disk size):
  `packages/benchmark/native/bench.mjs`, the informational `Native benchmark` workflow on Linux, macOS
  and Windows, `packages/native/cmd/krate-memtree`, and docs/native/benchmarks with Linux numbers.
- `krate native test` runs a project's `*.native.test.ts` files against the real shell with Node's
  test runner. The new `@krate/app/driver` module launches the app and drives pages (`evaluate`,
  `click`, `fill`, `press`, `text`, `waitFor`, `errors`, host `call`), several windows and views, and
  injected tray, menu and shortcut events. The shell's dev control channel gained `views`,
  `query-in` and `emit`. See docs/native/testing.
- Updater: delta updates, staged rollouts, channels and rollback. `krate native package --delta-from <dir>`
  writes signed pure-Go bsdiff patches from the newest earlier releases (install tree, macOS bundle,
  AppImage; unchanged and renamed files cost nothing) and lists them under `patches` in the feed; the
  client verifies the patch signature, every installed base hash and every written file, and falls back
  to the full download on any failure (1.0.0 to 1.1.0 of `examples/native-tasks`: 16 KB to 115 KB for a
  6.6 MB update file). Feeds take `rollout` (percentage, start, ramp), `critical` and `min_version`,
  decided by a stable bucket from a per-install random id; `krate native rollout` changes or halts them
  after release without re-signing. `{channel}` in the feed URL, `native.updater.channel`,
  `updater.setChannel()` and `package --channel`. A freshly updated version must confirm a healthy start
  (the shell does after the first page, or `updater.markHealthy()` with `confirm: "app"`); after a crash
  or timeout the next launch restores the previous version, reports it through `updater.status()` and
  does not offer that version again. New ids `krate/updater.markHealthy`, `.status`, `.ackRollback`,
  `.setChannel`; new `native.updater` keys `channel`, `maxStarts`, `healthTimeout`, `confirm`;
  `krate native patch` writes a patch for files the packager does not feed. All new feed fields are
  ignored by older clients, and old feeds work unchanged. A configured `native.updater` now links the
  updater area even when no code calls it.
- Rich clipboard formats: `clipboard.write({ text, html, rtf })` puts several representations on
  the clipboard together (Electron's `clipboard.write({ text, html })`); `readHtml`, `readRtf`,
  `formats`, `readFormat` and `writeFormat` read and write by MIME name on all three platforms
  (GTK targets, `public.html`/`public.rtf`, Windows `HTML Format` with the `CF_HTML` header and
  `Rich Text Format`).
- Mixed clipboard write: `clipboard.write({ text, html, rtf, image, files })` also takes a PNG `image`
  and absolute `files`, all put on the clipboard in one platform transaction (Windows: `PNG`,
  `CF_DIBV5`, `CF_HDROP` and a copy `Preferred DropEffect`; macOS: one item with the text types and
  `public.png`, plus a `public.file-url` item per file; Linux: one selection owner offering the text
  targets, `image/png`, `text/uri-list` and `x-special/gnome-copied-files`). A bad PNG or a relative
  or missing path fails with `bad_args`. `write` now resolves to the applied field names (`null` from
  an older shell, which ignores the new fields), and `writeMixed` throws when a field was ignored.
- Webview context menu: `native.window.contextMenu` (`default`, `none`, `custom`) and
  `menu.setContextMenu` per app, window or view. `custom` delivers a context event (kind, link,
  image and selection, spelling suggestions) that `menu.onContextMenu` answers with items drawn by
  the native menu code; `extend` adds items to the engine's menu. `krate:` item ids run the
  built-in editing, spelling and Inspect Element actions.
- `krate native dev --debug-go` builds the Go host with `-N -l` and runs it under a headless Delve
  (`--debug-addr`, `--debug-config vscode`); `--debug-host` starts node, bun and deno host children
  with `--inspect`. A missing `dlv` is diagnosed with its install command.
- The `@krate/core-<platform>` packages ship `krate-shell` next to `krate`, cross-compiled with
  `CGO_ENABLED=0` for all seven platforms. The compiler finds the shell in this order: `--shell`,
  `$KRATE_SHELL`, next to the running `krate` executable, a build from a Krate checkout.
- `krate native build` writes a runnable `dist-native/<os>-<arch>/<productName>` with `app/` next
  to it when a shell is available, so a TypeScript-only app needs no Go toolchain to build and
  package. `krate native build --release` falls back to the same layout without Go.
- Window chrome: `native.window.titleBar` hidden and none now work on every OS, with drag regions
  (`data-krate-drag`, `-webkit-app-region`, `app-region`), a native move and resize, double-press
  maximize, `transparent`, Windows 11 `backdrop` (Mica, Mica Alt, Acrylic), `titleBarOverlay`, macOS
  `vibrancy` and `trafficLightPosition`, document state, sheets, native tabs, the share menu
  (new `share` permission), `bundle.macos.agent` (`LSUIElement`) with run-time dock control, Windows
  thumbnail toolbar buttons and jump list tasks, through `@krate/app/chrome` and `sdk/chrome`. Linux
  is tested; macOS and Windows are untested until the CI native job passes. See the Window chrome
  page and `examples/native-chrome`.
- `krate native doctor` reports the Go toolchain, the shell, the system webview (through the new
  `krate-shell --doctor`), packaging and signing tools and the host runtime, and exits 1 when
  something the config needs is missing.
- Native plugins: a Go package plus a `krate-plugin.json` that ships reusable native capabilities.
  `native.plugins` enables local directories, npm packages and Go modules; ops are called as
  `plugin/<name>.<op>` (lowerCamel op names like the SDK ids, `info` or `cpuLoad`, bound to the exported Go
  function by capitalizing the first letter or by the manifest's `go` field) through a generated, typed `krate/plugin/<name>` module (calls, streams,
  signals) and gated by `plugin:<name>.<permission>`, which a build derives from the code, scopes
  per window and shakes per op in release builds. The app runs under a per-app shell built with Go
  (`krate native doctor` reports the toolchain as required). `krate native plugin init <name>`
  scaffolds one; `examples/native-plugin` is a complete app. New diagnostics `KR7250` to `KR7257`.
- Files: `native.fileAssociations` becomes macOS document types (with exported UTIs where macOS has
  none), MSIX file type associations, NSIS ProgID and registry entries (removed on uninstall) and a
  Linux `MimeType` with a shared-mime-info file in the deb, rpm and AppImage. `onOpenFile` and
  `openedFiles` (`@krate/app/app`, Go `app.OnOpenFile`) deliver the files an app is launched with,
  handed over by a second launch (apps with file associations take the single-instance lock
  automatically) or sent by macOS, and grant them to the `fs` scope like a dialog pick;
  `onFileDrop` (`@krate/app/window`, Go `window.OnFileDrop`) reports the real paths of files
  dropped on a view while the page keeps its HTML5 drop events. `krate-shell` takes files after the
  app directory. See `examples/native-files` and docs native/files.
- Camera, microphone, screen capture and location with app-controlled permissions: the page's
  `getUserMedia`, `getDisplayMedia` and geolocation requests go to the SDK (`@krate/app/media`,
  Go `sdk/media`) instead of the engine's policy. A `native.media` policy per kind (`prompt`,
  `allow`, `deny`), remembered decisions per app and per view, a request handler
  (`onRequest`) and a native prompt decide; a window or view scope without the new `media` or
  `location` permission is denied, and the build derives both from the UI code. An allowed request
  also goes through the operating system's consent (macOS TCC, the Windows consent store, the Linux
  Camera portal). `native.media.usage` writes the macOS usage descriptions, packaging adds the
  device entitlements and MSIX capabilities, and `KR7290` warns when a description is missing.
  `media.sources` lists screens and windows on macOS and Windows; no engine accepts a chosen source.
- Native web contents controls per view: the print dialog and PDF output (`@krate/app/page`
  `print`, `printToPdf`), find in page with match counts, zoom (Ctrl or Cmd plus, minus and 0 keep
  working), a PNG capture of a view, downloads the page starts (`@krate/app/downloads`: a save
  dialog or a configured folder, progress, completion and cancel events) and cookies and site data
  (`@krate/app/cookies`). New permissions `page`, `downloads` and `cookies`; see [Web
  contents](https://kratejs.com/docs/native/webcontents/). WebKit keeps no cookies for the app's
  custom scheme, so the cookie calls take an http(s) URL on Linux and macOS.
- Electron's advanced process features, where the system webviews allow them (docs native/processes):
  worker processes (`native.workers`, `@krate/app/worker`, Go `sdk/worker`: a TypeScript module on Node, Bun
  or Deno, a Go program or an executable, started by name, with per-worker narrowed SDK permissions, logs in
  the app log, a restart policy and crash events, and two-way messages), message ports between views, windows
  and workers (`@krate/app/port`: a channel's ends are handed to scopes that hold `port:receive`; the engines
  cannot share a real `MessagePort`, so the port is shell-backed), offscreen rendering (`@krate/app/offscreen`:
  a never-shown window plus PNG or BGRA snapshots from WebKitGTK, WKWebView and WebView2 at up to 60 a second
  with dropped-frame counts; about 230 snapshots a second of an animated 800x600 page on the Linux sysroot),
  automation (`native.automation`, dev and `native.debug` only: CDP on WebView2 with in-process commands, the
  WebKit remote inspector on WebKitGTK, Safari inspection on WKWebView) and browser extensions
  (`native.extensions`: WebView2 and macOS 15.4+, unsupported on WebKitGTK). New permissions `worker`, `port`,
  `port:receive`, `offscreen`, `automation`, `extension`. See `examples/native-procs`.
- Remote content: web pages in views and windows that cannot reach the app (`@krate/app/remote`, Go
  `sdk/remote`, new permissions `remote`, `remote:intercept` and `remote:network`, derived from the code
  like the other SDK ids). A remote view has its own web context, configuration or profile with no handler
  for the app scheme, no bridge and an empty permission scope; it may navigate only to the origin it
  started on and an allowlist (everything else opens in the system browser or is dropped, popups load in
  place); permissions are denied and downloads cancelled. Storage is a partition: the default remote one
  (never the app's), `persist:name` or an in-memory `name`. The app talks to a page only over an opt-in
  message channel with origin checks in both directions. Declarative request rules per partition (block,
  redirect, headers, with URL patterns and a request stream) with capability reporting, a user agent and
  proxy per partition, certificate errors that end the load unless the app accepts the host, HTTP logins
  answered by the app, and client certificates from PEM files on Linux. WebKitGTK is tested; WKWebView and
  WebView2 compile and have GUI tests that CI runs. Windows has no per-partition proxy; subresource
  redirects and headers are not possible on WebKit. See docs/native/remote and `examples/native-remote`.
  A real find on the way: `@krate/app` modules that import another module and export a function under a
  name the other declares (`onEvent`) were linked to the wrong function, so the remote module exports
  `onRemoteEvent`.
- Krate Native rows in the compatibility matrix (Linux verified, macOS and Windows untested) and
  size, cold-start and memory budgets in `packages/native/budgets.json`.
- Native OS integration SDK areas, each a Go package and a `@krate/app/<area>` module: `badge`
  (app icon badge, progress and urgent flag: NSDockTile, ITaskbarList3, Unity LauncherEntry),
  `screen` (displays, a window's display, centering, display changes), `power` (battery, idle,
  suspend, resume, lock, sleep blockers), `login` (launch at login), `theme` (system light, dark and
  high contrast, with native title bars following it) and `crash` (JSON crash reports for Go panics
  and webview process crashes under the app's log directory, a crash event, and automatic view
  reload). New permissions `badge`, `screen`, `power`, `theme` (granted by default) and
  `power:inhibit`, `login`, `crash`. Linux is verified against private D-Bus buses, a GTK window and
  the real shell; macOS and Windows are written and compiled, with GUI tests that CI runs.
- `krate native check` and native builds warn about oversized images, large inlined `data:` URLs,
  web fonts, compositing CSS effects and long lists without windowing (KR7270 to KR7274; thresholds
  and a silence list in `native.lean`). Native builds no longer preload lazy chunks, ship no
  script or config block on pages without client code, and write no `.br`/`.gz` siblings.
  `krate native dev` has a Memory panel (PSS, private dirty, DOM nodes, JS heap where available).
- Windows: clicking a toast after the app has quit starts it again. Toasts use protocol activation
  with a per-app URL scheme (registered under `HKCU` at run time, by the NSIS installer and in the
  MSIX manifest, now with `uap3:Protocol` so the URL reaches the executable); a new process hands the
  click to the running instance or, when none runs, delivers it to the page as the first
  notification event. The tray icon is verified to come back on `TaskbarCreated`.
- Windows: the NSIS installer's WebView2 check follows Microsoft's registry locations, and
  `native.bundle.windows.webview2` (`download`, `embed`, `fixed`, `none`, with `webview2Path`)
  chooses how a missing runtime is handled. A shell that cannot find the runtime shows a message box
  with the download link instead of exiting silently.
- Deno host children: recent Deno versions need `unix:<socket path>` in `--allow-net` to listen on
  the child's socket; the dev command now carries `{socket}`, which the shell fills in per run
  (`deno compile` gets plain `--allow-net` for unix targets). A new end-to-end test runs Node, Bun and
  Deno children through the real shell.
- CI: the `native` job also runs on `ubuntu-24.04-arm` and `windows-11-arm`; tools with no arm64
  build are skipped with a notice (`optional_runtimes`, `optional_tools`) and never fail
  `KRATE_REQUIRE_E2E` falsely. Packaging smoke steps sign with throwaway keys (gpg, a self-signed
  macOS identity in a temporary keychain, a self-signed Authenticode certificate) and verify them.
- Fixed: `krate native sign` on Linux signed only the `.deb`; the `.rpm`, `.tar.gz` and AppImage names
  were never matched. Found by signing the real packages with gpg in the new CI smoke step.
- Native budgets accept entries for any platform (`darwin-arm64`, `windows-amd64`, ...) with the
  same measured-plus-headroom rule and fail when a recorded entry is exceeded; platforms without
  entries print a paste-ready `BUDGET-RECORD` block.
- A top-level `viewTransitions` no longer reaches the desktop app (it hung the docs site's window on
  WebKitGTK); `native.viewTransitions: "auto"` opts in.
- Linux: request body streams are only touched on the main thread. WebKit shares their FormData
  with the UI-side request and it is not thread safe; the old code crashed the process (SIGSEGV in
  `gtk_main`) about once in a few hundred requests under load.

### Breaking

- MCP: `krate mcp` lists the **core** tool profile by default: 50 tools instead of 61. Aliases and
  tools another tool covers (`get_history`, `list_changes`, `explain`, `apply_fix`), one-off migrations
  (`upgrade`, `migrate_nextjs`) and gated tools the project has not enabled (`dev_server`, `page_check`,
  `browser_eval`, `typecheck`, `format_file`) stay callable but are not listed, and the server
  instructions name them. `krate mcp --tools all` or `"tools": "all"` in `.krate/mcp.json` lists every
  tool. `list_routes` returns `{ count, routes }` and `search_docs` returns `{ query, results }`
  instead of bare arrays.

- `ssr.apiRuntime` is validated: a value other than `"quickjs"`, `"node"`, `"bun"`, `"deno"` or
  `"scriptc"` (case-insensitive) is now a config error. Before, any other value ran the API routes on the
  Node API sidecar without saying so. Use `"node"` for that, or remove the key for the embedded runtime.
  `ssr.middlewareRuntime: "scriptc"` is also rejected.
- Output-quality changes that can affect a site (details under Fixed):
  - heading ids keep doubled hyphens like GitHub (`#go-components--api-routes`), so external links to
    the old collapsed ids of such headings stop matching;
  - `<Link>` no longer prefetches on scroll into view; use `prefetch="viewport"` or `prefetch: "viewport"`;
  - production builds precompress by default; set `compress: { brotli: false, gzip: false }` to opt out;
  - the docs search module moved from `/docs/search/search.js` to a hashed name and loads on first use
    (`search.load: "eager"` restores the script tag);
  - the client runtime defines only the exports the site's code uses on `window`; a script the build
    cannot see that calls another export needs `clientRuntime: { exports: "all" }`.
- `outDir` values that are or contain the project root, pages directory or public directory
  (such as `".."`) fail with `KR8350` before anything is deleted. `krate build` and
  `krate clean` share the check; with `outDir: "."`, `krate clean` used to delete the project.
- CSS scope handles read by browser code or passed to an npm island fail with `KR8330`, and a
  CSS getter or setter read by a build-time component fails with `KR8331`. Both used to crash
  at runtime.
- `krate doctor` exits 1 when the config does not load or the cache is unwritable.
- `process.env` in API routes, middleware and build-time evaluators is now the shell plus
  `.env` files with the shell winning, on every runtime. Code that relied on a shell variable
  being absent will see it.
- Shadcn components built on `radix-ui` need Preact 11; current shadcn passes `ref` as a prop.
- Under a base path, `<Link>`, `navigate()`, `krateRouter` and `redirect()` add the prefix
  themselves, including when the path already starts with it. Remove a prefix you wrote by hand,
  and stop passing `location.pathname` to them.
- Under a base path, config `redirects` match and send paths under it, and a root-relative
  `Location` from an API route, middleware, `redirect()` or a server action gets the prefix.
  Remove a prefix you wrote into a destination or `Location` by hand.
- A path in `site.url` now sets the base path. To keep a site at the root behind a proxy that
  strips the prefix, set `basePath: "/"`.
- Build-time expression folding (the JS-engine fallback and `getCollection()` chains) runs in a
  QuickJS VM with only the ECMAScript built-ins, `structuredClone` and `console`: no `fetch`,
  `crypto`, timers, `process` or `require`. There `localeCompare`, `toLocale*String` and
  `Date.prototype.toString` (`String(date)`, template literals) throw, so an expression or a
  collection sorted with them stays a run-time value instead of being folded with the build
  machine's locale and time zone. An expression that reads `globalThis` stays a run-time value
  too.
- `krate migrate nextjs --apply` moves the original `app/` (or `src/app/`), a migrated Next
  `pages/` tree and a Next 16 `proxy.ts` into the backup, so Krate does not build them next to
  the migrated copies; `krate migrate rollback` moves them back. Project modules that routes
  import (through relative paths or tsconfig `paths` such as `@/`) are rewritten in place, with
  backups, so `--apply` needs `--force` when any are planned.
- `krate migrate nextjs` no longer writes `NEXT_PUBLIC_*` values from `.env*` into source. It
  renames the reads to `KRATE_PUBLIC_*` and lists the variables to set for the build.
- Pages under an async layout render per request: an async `_layout.tsx` and everything below it
  run at request time, so a static page beneath one becomes server-rendered (the build lists each).
  `KR7101` now means a `template.tsx` or `error.tsx` below an async layout, and `KR8013` fires only for
  a React-library hook outside `"use client"` or a compiled component in a synchronous static layout.
- Node server bundles (API routes, server actions, SSR pages, per-request metadata routes) now bundle
  every import that resolves outside `node_modules` (workspace packages, tsconfig `paths` such as `@/`)
  instead of leaving it external, where plain Node could not load it.
- Deployed servers read the key that seals inline server-action arguments only from
  `KRATE_ACTION_SECRET`; it is never written into a deploy bundle. Set it in the deployment's
  environment when inline actions capture values (the deploy warns).
- A QuickJS API route that times out returns 504 instead of 500, and `request.signal` is aborted.
- Page config moved from an inline `window.__KRATE_CFG__` script to a
  `<script type="application/json" id="__krate_cfg__">` block, written only when needed. Code that read
  `window.__KRATE_CFG__` must read the block.

### Added

- `krate mcp install`: write or merge project-scoped MCP client configs (`.mcp.json`,
  `.cursor/mcp.json`, `.vscode/mcp.json`) with `--client`, `--dry-run`, and `--force`; newly
  scaffolded apps (`create-krate-app`) include a `.mcp.json` that starts the local krate through
  `npx --no krate mcp`.
- Dev source locations for visual editors: with `devServer.sourceLocations: true` or
  `KRATE_DEV_SOURCE_LOCATIONS=1`, `krate dev` marks every intrinsic element of the project's own JSX
  with `data-krate-src="path:line:col"` (the opening tag's `<`, columns in UTF-16 units), the roots of
  `.map` callbacks and conditional branches with `data-krate-dyn`, and the roots of component instances
  with `data-krate-comp`, the chain of call sites. It covers server markup, runtime-created DOM, islands
  and markdown blocks; production builds never carry it. See docs/features/source-locations.
- MCP tools `jsx_inspect`, `jsx_edit` and `list_components` (outside the core profile): inspect the JSX
  element at a source location, edit it with structured ops (attributes, classes, style, text, move,
  remove, insert with imports, extract component) as a re-parsed minimal diff, and list the exported
  components with props read from their TypeScript types and usage counts.
- `@krate/scroll`: smooth scrolling with the API of Lenis 1.3 (`lenis`, `lenis/react`, `lenis/snap`),
  written for Krate with no dependency on `lenis`. `<SmoothScroll>` (alias `ReactLenis`) renders its markup
  on the server and starts after hydration; `useLenis`, `createLenis` and `createScrollState` read the
  instance and its state as signals; `@krate/scroll/snap` ships only when imported. A root instance in a
  layout persists across soft navigations, and the SPA router scrolls to the top, to hashes and back to
  saved positions through it. In a `"use client"` component the build resolves it to a Preact island build.
  `krate migrate nextjs` moves `lenis`, `lenis/react`, `lenis/snap` and the `@studio-freight` packages to it.
  See docs/features/smooth-scroll.
- MCP: `git_diff` shows working-tree changes against HEAD (protected files are named, never diffed);
  `krate mcp --allow-tasks dev,browser,...` enables gated tools for a session; `search_docs` reads one
  page by `slug` (with `offset`), for clients without MCP resource support; `edit_file` takes `path`
  like the other file tools; `get_diagnostics` labels each entry `source: "build"` or `"check"` with a
  summary and counts; read tools follow `node_modules` links to packages outside the project (pnpm
  workspaces, `npm link`). Server instructions now carry the core Krate API facts agents otherwise
  guess.

- Build-time (static) route handlers: GET-only route handlers under `src/pages/**/route.{ts,tsx,js,jsx}`
  (mapped directly to their public URL, route groups stripped) and `src/api/**` routes under
  `output: "static"`, with `export const dynamic = "force-static"`, or with `generateStaticParams` now
  run at build time and write their responses directly to `dist/` with no runtime API sidecar. Dynamic
  segments (`[slug]`, `[...slug]`, `[[...slug]]`) expand via `generateStaticParams()`, `ImageResponse`
  handlers render PNGs in pure Go, parent-directory collisions write `<url>/index.<ext>` with a `200`
  rewrite, and extensionless outputs record their `Content-Type` in `dist/.krate/static-routes.json` for
  `krate serve` and static deploy adapters (`_headers`, `_redirects`, `vercel.json`). Non-GET handlers,
  `dynamic = "force-dynamic"`, missing `generateStaticParams`, and request-dependent reads (`headers()`,
  `cookies()`, `request.headers`, `request.cookies`, `searchParams`) fail with `KR7135`.
  Large responses (a 1200x630 `ImageResponse` with an embedded data-URL logo, multi-megabyte text) are
  read in full, and a failed build-time script (static routes, metadata routes, `generateStaticParams`,
  prerendered endpoints) reports its exit status, whether stdout was empty, and the stderr tail.
- Build-time prerendering for async pages with `generateStaticParams` (and non-dynamic async pages
  under `output: "static"`): each param set is rendered once through the staged SSR driver with
  thenable `params`, resolved `<Suspense>` boundaries, `"use client"` island hydration chunks, and
  merged `generateMetadata`/`metadata` head tags, then written as SSG HTML. Under `output: "static"`,
  prerenderable async pages succeed with no SSR server in `dist/`, while pages that require
  request-time APIs (`headers()`, `cookies()`, `searchParams`, `dynamic = "force-dynamic"`, or
  dynamic async routes without `generateStaticParams`) still report `KR7103`. In non-static mode,
  pages that read request-only APIs during prerendering fall back to request-time SSR with a note,
  and ISR pages (`revalidate`) keep ISR while seeding their initial HTML.
- Experimental `ssr.apiRuntime: "scriptc"` (production only): `krate build` compiles the TypeScript API
  routes that scriptc accepts, from their original sources, into one native executable
  (`.krate/api-scriptc-server`), and `krate serve` runs it as a sidecar behind the same secret,
  middleware, body limits and route budgets as the Node sidecar. Each route is checked with
  `scriptc coverage`; one scriptc rejects, with a default export, or Node-only keeps its existing
  runtime and is reported as KR7238 (an error with `ssr.scriptcStrict: true`). A missing scriptc or
  linker is KR7236. `.krate/api-scriptc.json` records where each route runs. `krate dev` keeps the
  embedded runtime and says so once. A route that imports `@krate/*` or `next/*`, or uses
  `request.cookies`, `request.nextUrl`, `after()`, `revalidatePath()`, `revalidateTag()` or the request-store
  helpers (in itself or a local module it imports), is not compiled and runs on QuickJS with KR7238. See docs
  features/api-routes. `ssr.apiRuntime` is now validated (see Breaking).
- Benchmarks page (docs guides/benchmarks) with cold build time, client JS size, API route and
  runtime-component SSR throughput against Next.js, Vite, Astro, SvelteKit and Remix. Scores live in
  `packages/web/src/data/benchmarks.json`, written by `node packages/benchmark/src/run.mjs publish`;
  the docs page, the README block and the landing page all read from it, and CI checks they agree.
- `@krate/auth` types can be augmented: `SessionUserExtensions` (fields on `session.user`) and
  `UserExtensions` replace the built-in field of the same name, so `role: Role` narrows `role`; the
  interfaces are empty by default and the existing types are unchanged. `DefaultSession` is exported
  under Auth.js' name. See docs features/authentication "Typing extra session fields". The package's
  `pnpm typecheck` compiles type tests with and without an augmentation.

- `krate migrate nextjs` converts a `declare module 'next-auth'` augmentation of `Session` or `User`
  into `declare module '@krate/auth'` (`src/types/krate-auth.d.ts`, the original moves into the backup) and
  maps `DefaultSession` imports; an unrecognised shape is a manual item that quotes the declaration.

- `krate migrate nextjs` leaves a stub at the old path of a moved file that a sibling workspace package
  references (a stylesheet `@import`s the moved copy, a module re-exports it; an image keeps a copy and a
  manual item). The stubs are in the backup manifest and `krate migrate rollback` removes them.

- `outputFileTracingRoot` config key (a path, relative to the project or absolute; the monorepo root).
  With it, `krate deploy --target node` writes the same layout as Next's standalone output:
  `dist/.krate/server/<project below the root>/server.mjs`, included files at
  `dist/.krate/server/<path below the root>`, and the traced `node_modules` at
  `dist/.krate/server/node_modules`, which Node finds from the nested `server.mjs`. The server starts in
  its own directory, so `path.resolve(process.cwd(), '../sibling/dist/x.mjs')` works as it does in
  `.next/standalone`. `outputFileTracingIncludes` globs may then leave the project (`../render/dist/w.mjs`,
  `../../node_modules/.pnpm/pkg@*/node_modules/pkg-*/*`) as long as their real path stays inside the
  root. Without the key the output is unchanged. The root must contain the project. Include globs no
  longer walk pnpm store directories that no glob segment can reach.
- `krate migrate nextjs` translates `output: 'standalone'` to `deploy: { target: "node" }` and, with
  `--update-package`, rewrites the `build` script to `krate deploy` and `start` to
  `node dist/.krate/server/<project below the root>/server.mjs`. A static `outputFileTracingRoot`
  (`path.resolve(import.meta.dirname, '../..')`, `__dirname`, `process.cwd()` and `fileURLToPath`
  variants) becomes `outputFileTracingRoot`, and `outputFileTracingIncludes` that leave the project are
  carried over when the root contains them. `transpilePackages` is checked with the resolver: when every
  package resolves (workspace source or a compiled package) the key is dropped with an info line, and a
  package that does not resolve gets a manual item that says why (not installed, or its `main`/`exports`
  point at a file that does not exist). `turbopack.root` that equals the project, tracing root or
  `envDir` is dropped with an info line; `turbopack.resolveAlias` gets a tsconfig `paths` hint;
  `turbopack.rules` stays a manual item.
- First-class instrumentation. `instrumentation.ts` (or `.js`, `.mjs`) in the project root or `src/`
  exports `register()`, which runs once per server start: in the primary process of the Node API
  sidecar, awaited before that process forks its cluster workers or listens (never in a worker or the SSR
  renderer), and once before `startNodeServer` in the node deploy bundle. The server is not ready until
  it resolves (`/readyz` answers `503 instrumentation-pending`). A `register()` that throws, or a
  module that fails to load, is logged as `An error occurred while loading instrumentation hook: ...`
  and is a startup failure: `krate start`/`serve` and the node deploy bundle exit with status 1,
  `krate dev` stays up and retries after the file is rebuilt (see Fixed). The Node sidecar now
  starts even when every API route is embedded if the file exists. State `register()` puts on
  `globalThis` is not visible to cluster workers; see docs/guides/self-hosting. Other deploy targets
  warn that they do not run it.
- `export const runtime = "nodejs" | "edge"` in an API route is honored: `"nodejs"` serves the route
  from the Node sidecar, `"edge"` keeps it on the embedded runtime.
- `has` and `missing` conditions on `redirects`, `rewrites` and `headers` rules, with Next.js semantics:
  `{ type: "query" | "header" | "cookie" | "host", key?, value? }`, a `value` regex anchored as a whole,
  presence-only items captured under the key's name, named groups usable in `destination`. Redirects
  take `statusCode` (301, 302, 303, 307 or 308), which wins over `permanent`.
- Redirect, rewrite and header sources use Next.js (path-to-regexp 6) syntax: `:name`, `:name*`,
  `:name+`, `:name?`, `:name(regex)`, unnamed `(regex)` and `{...}` groups, plus a leading negative
  lookahead inside a parameter (`/store/:slug((?!compare$)[^/]+)`). `/x/*` with `:splat` and the
  `path.Match` header globs still work. A regex RE2 cannot run (lookbehind, a backreference) is the
  new error KR8355 at config load instead of a rule that never matches.
- `headers[].headers` also accepts Next.js' `[{ key, value }]` array (order kept, the last repeated
  name wins), in the Go config and in the server handler of `krate deploy --target node`.
- `images.remotePatterns` entries take `protocol`, `port` and `search`, enforced like Next.js (a field
  that is not set allows anything). Before, only `hostname` and `pathname` were checked.
- `import.meta.dirname` and `import.meta.filename` work in `krate.config.ts` and the modules it imports,
  next to `import.meta.url`.
- `envPrefix` config key (a string or a list, default `["KRATE_PUBLIC_"]`): the name prefixes of the
  environment variables inlined into client code and static output, like Vite's `envPrefix`. Each prefix
  must end in `_`; an empty one is a config error because it would expose every variable. Existing apps
  are unchanged. The cache fingerprint includes the list.
- `site.icon` writes `<link rel="icon">` on every page that sets no icon of its own. Without it no favicon
  link is emitted, as before.
- `krate migrate nextjs` moves `@react-three/fiber` and `@react-three/drei` code to `@krate/three` when every
  fiber and drei API the project's modules use is provided, and adds `@krate/three` to `package.json`. The 3D
  pages then stop shipping React, react-dom and a second copy of the React libraries around the canvas (on
  one large app, Radix was bundled once per runtime). One unsupported API anywhere (another drei helper,
  `<Environment preset>`, fiber's `reconciler`, a package built on fiber) keeps every fiber module on the
  real-React island, and the report names each blocking use.
- `@krate/three/drei`: drei's `OrbitControls`, `Environment` (rendered from `Lightformer` children, or a `map`),
  `Lightformer` and `useGLTF` (with the Draco and Meshopt decoders), with drei's props and behavior. The loader
  and its decoders are bundled only into pages that call `useGLTF`. `OrbitControls` are three's, set up to behave
  like drei's three-stdlib ones: a fixed zoom step per wheel event, and no pointer capture on press (so a click's
  pointerup still reaches listeners on the canvas, such as an app's own surface picking).
- `@krate/three` runs in Preact islands: a `"use client"` component of a server-rendered page resolves
  `@krate/three` and `@krate/three/drei` to island builds with the same React-style API, rendered by the
  island's Preact through a DOM-like host in the engine. A scene error reaches the error boundary around the
  `<Canvas>`, as in R3F.
- `@krate/auth`: `auth.signIn(provider, { redirectTo })` and `auth.signOut({ redirectTo })` for server
  actions and route handlers (same flow and cookies as the CSRF-protected endpoints, then a redirect;
  `redirect: false` returns the URL), and `auth.auth()` with no argument reads the session of the current
  server component, action or route handler. API route handlers now run in the request scope that
  `headers()`, `cookies()` and `redirect()` read, on the Node and the embedded runtime, and a server action
  may redirect to an absolute URL with a thrown `redirect()` signal. `defineAuth` accepts a function that
  returns the options, and a provider factory listed without being called.
- `krate migrate nextjs` ports next-auth v5 to `@krate/auth`: `NextAuth(...)` becomes `defineAuth(...)`,
  `next-auth/providers/*` and `next-auth/react` imports are rewritten, `cookies.prefix: "authjs"` keeps the
  Auth.js cookie names (and database sessions) working, and `@auth/drizzle-adapter` is kept. Whatever has no
  equivalent is a manual item that says what to do, so next-auth is never left to fail at run time.
- Cloudflare: `deploy.cloudflare.cache: true` stores cacheable SSR responses (200 GET with a public
  `Cache-Control`, no `Set-Cookie`, no credentials) in `caches.default` and marks them with
  `X-Krate-Edge-Cache: HIT|MISS`. A `fetch(request, env, ctx, next)` on the default export of
  `src/cloudflare.ts` (or `deploy.worker`) now wraps Krate's handler; it used to be ignored, so a module
  that exported an unrelated `fetch` must remove it.
- Async layouts: `_layout.tsx` may be async, read the session or database, and call `redirect()` or
  `notFound()` to guard its subtree.
- Compiled React components (lucide icons, Radix and shadcn primitives) render inside async pages and
  layouts: stateless ones become HTML with no JavaScript, stateful ones are server-rendered and hydrated
  as islands. One copy of each package is shared by every island and boundary on a page, so module
  stores (sonner's `toast()` with a layout `<Toaster />`, zustand, jotai) are page singletons. A
  `ThemeProvider` that only adds a `<script>` is lifted out of a layout.
- Real-React islands for libraries built on `react-reconciler` (`@react-three/fiber`, drei,
  `react-konva`): detected automatically or listed in `react.islands`, client-rendered with
  `client:fallback` text, and bundled with the project's own `react` and `react-dom` only on pages that
  use them. `"use client"` modules that import such a library run on real React.
- Server actions: exports built by a wrapper (`export const save = createAction(...)`), default and
  renamed exports and named re-exports; each export is checked to be a function when the module loads.
  Inline `"use server"` functions in server components and async layouts are hoisted into action
  modules, and the values they capture are sealed (AES-256-GCM, bound to the action) in the action URL.
- Metadata routes (`robots.ts`, `sitemap.ts`, `manifest.ts`) with `dynamic = "force-dynamic"` or
  `revalidate` run per request on `krate serve`, dev and the node, vercel and netlify targets, with
  `headers()` and `cookies()`. `KR7134` warns when that is set inside a dynamic segment.
- `serverExternalPackages`: packages kept external in Node server bundles. A `.node` native addon is
  detected and its package made external automatically, and the route runs on the Node sidecar.
- `krate deploy --target node` traces external packages (with their dependencies and the installed
  platform binary) into a minimal `node_modules` next to `server.mjs`, and `outputFileTracingIncludes`
  copies files the server reads at runtime. See the new self-hosting guide.
- `envDir` loads `.env` files from another directory, such as a monorepo root.
- `export const maxDuration = N` in an API route sets its timeout on every runtime, the Vercel function
  config included (default 30 s).
- `after()` from `@krate/runtime/server` runs work after the response is sent (`waitUntil` on serverless
  targets). `request.nextUrl` is available in API routes on every runtime.
- `@krate/runtime/testing`: `callRoute` and `runAction` call an API route or server action in a unit
  test without a server. See the new testing guide.
- Cloudflare: `import { env } from "cloudflare:workers"` and `getPlatform()` / `getCloudflareContext()`
  reach every binding and `ctx` per request; the exports of `src/cloudflare.ts` (or `deploy.worker`),
  such as `scheduled`, `queue` and Durable Object classes, are merged into the generated Worker.
- `trailingSlash: "always" | "never" | "ignore"`, honoured by `krate serve` and every server target.
- `cssImportRoots`, and CSS `@import` of `.css` files inside the workspace root or through
  `node_modules`, so a sibling monorepo package can share tokens.
- `<Link basePath={false}>` and `<a data-krate-no-base>` link to pages outside the base path; the
  `KR7144` hint points at them.
- `<html>` and `<body>` attributes: `site.htmlAttributes` and `site.bodyAttributes` in the config, and
  `<html className="dark" />` / `<body className="..." />` inside `<Head>` per layout or page (merged
  site, layouts, page; per request on SSR pages). The Next migrator moves root-layout `<html>` and
  `<body>` attributes there.
- `Head`, `Link`, `Image`, `Script`, `Style`, `Icon`, `Suspense` and `SyntaxHighlight` are exported from
  `@krate/runtime` and work in any component module, islands included.
- A 404, 403 or 401 page that is SSR, async or uses runtime components renders per request with its
  status on `krate serve`, dev and the server targets; `output: "static"` still prerenders it.
- `KR8353` warns when a `<Head>` value cannot be computed at build time, so crawlers would not see it.
  Head values may use `URL` and `encodeURIComponent`.
- `krate migrate nextjs` maps `next/font/local` and the `geist` fonts, keeps `maxDuration` in API
  routes, drops `runtime` and `preferredRegion`, maps `after()`, types `NextRequest` and adds cookie
  methods to the `NextResponse` shim, and translates `serverExternalPackages` and
  `outputFileTracingIncludes`.
- Compatibility matrix rows for sonner, cmdk, embla-carousel-react, @dnd-kit, @tanstack/react-table,
  next-themes and `motion/react` (tested in Chromium with the real packages), and for the real-React
  libraries.
- `@krate/auth`: authentication in the style of NextAuth, configured from the new `auth` key in
  `krate.config.ts`. 56 built-in OAuth and OpenID Connect providers, credentials, email magic
  links and Resend, JWT or database sessions, a Drizzle adapter for SQLite, PostgreSQL and MySQL,
  TOTP two-factor authentication with backup codes, passkeys (ES256, EdDSA and RS256), route
  protection from `auth.protect` rules, and a browser client. It runs in the embedded runtime, so
  API routes and middleware need no Node.js process.
- `auth` is validated at load time: unknown keys warn, invalid values fail the build, secrets in
  provider options are rejected with a pointer to `AUTH_<PROVIDER>_SECRET`, and database
  sessions, two-factor authentication and passkeys fail without `auth.adapter.dialect`.
- The serializable part of `auth` is delivered to API routes, server actions and middleware as
  `globalThis.__KRATE_AUTH_CONFIG__`, so packages that stay external in the Node sidecar read it
  too.
- The embedded QuickJS runtime installs each group of Web APIs the first time code reads one of
  its globals, so creating a VM costs about 1.4 ms instead of 3.2 ms. Config and
  Tailwind evaluation, `generateStaticParams`, metadata and isolation-mode API requests get
  faster. Pooled API and middleware workers preload the groups the build found in their
  sources (all of them for builds without that list).
- The API runtime compatibility reference cites the QuickJS vs Node differential corpus case
  by case. Rows whose cases record a difference from Node are partial and name it: `URL`,
  `Headers`, `Blob`, `atob`, `Event` and `crypto.getRandomValues` moved from supported.
- API routes and middleware built for the embedded QuickJS runtime are checked against its
  Web API surface: a global it lacks (`TransformStream`, `WebSocket`, `Buffer`,
  `crypto.subtle.encrypt`, ...) is a `KR7160` warning at the first use, once per file or
  dependency. Run-time `NotSupportedError` messages carry the same code. The supported surface
  is listed in the new API runtime compatibility reference, generated from the ledger the
  compiler checks against.
- `logs: { enabled: true }` saves each `dev`, `build`, `serve`, `start`, `check` and `deploy`
  run's console output to `.krate/logs/<timestamp>.log` (`logs.dir`, `logs.keep`, default 20).
- `krate upgrade [version|tag]` moves the project's `@krate/*` packages to the latest or a given
  version with the project's package manager (`--dry-run`, `--global` for the installed CLI).
- A once-a-day "new version available" line, from a cached registry lookup. Off with
  `updateNotifier: false`, `CI`, `KRATE_NO_UPDATE_NOTIFIER`, a non-terminal stderr or `--json`.
- `krate doctor --fix` aligns an older `@krate/core` with the binary, adds `.krate` and the output
  directory to `.gitignore` and removes a `.krate` cache left by another version.
- `krate explain <code>` prints the cause, fix and docs link of a diagnostic code (`--json`).
- `krate dev --open`, a LAN URL when the server listens on the network, `--qr` to add a QR
  code for it, and `--repl` for `r`, `o`, `c` and `h` terminal shortcuts (followed by Enter). A
  restart no longer opens another browser tab.
- `krate build` prints a per-route gzip size table with the change since the last build
  (`--no-summary` hides it).
- `krate info` prints a paste-ready environment report for bug reports (`--json`).
- `krate clean --dist`, `--cache` and `--all`, and the space each removal freed.
- The dev overlay shows a failing SSR renderer, API sidecar or middleware with the last 40
  console lines, and keeps showing it to tabs that connect before it recovers.
- `site.url` says where the site lives: `https://example.com/example/a` serves it under
  `/example/a` with no `basePath`.
- `basePath: false` on a redirect rule matches and sends paths outside the base path, as in
  Next.js.
- `KR7144` warns about a plain `<a href="/x">` or `<img src="/x">` under a base path.
- `krate deploy --target gh-pages` warns about a `CNAME` file together with a base path, because
  GitHub Pages serves a custom domain at its root.

- `KR8360` warns when a conditional renders the same component in both branches but the build
  cannot keep one instance: render-prop children, a differing `ref` or spread, a side-effecting
  test, a lazy component, or a wrapper element built by each branch.
- MCP: `move_file` updates the imports that point at the file, and its own, in one undoable
  transaction. `delete_file` warns about remaining importers.
- MCP: `format_file` runs the project's prettier or biome, opted in with `"format"` in
  `allowTasks`. It used the compiler's printer, which put a whole JSX page on one line.
- MCP: checks that name an element report a source line, marked `approximate`, and diagnostic IDs
  are unique. `get_diagnostics` and `audit_page` refuse an unknown route, and `audit_page` counts
  follow its filters.
- MCP: every tool scrubs the project path from its output, on Windows too.
- MCP: `create_page` accepts catch-all routes, reports project-relative paths, and its templates
  build. `browser_eval` honours `timeoutMs` for the expression. `dev_server` stops the server
  gracefully. `get_logs` accepts `since: "10m"`. Installed versions are found in workspaces.
- MCP: 28 new tools and 5 new prompts, for 60 tools and 13 prompts: live dev server state and
  errors, page and bundle explanations, project metadata, `env_check` (names only), audits,
  guided upgrades, and browser checks. `dev_server`, `typecheck`, `page_check` and
  `browser_eval` need `dev`, `typecheck` or `browser` in `allowTasks`. See the MCP docs for the
  comparison with Next.js.
- `krate dev` writes `.krate/dev-server.json` and `.krate/dev.log`, and serves `/__krate/state`.
- `KR8351` for a CSS-signal trigger or content that has no partner, and `KR8352` with a specific
  hint for build-time "cannot evaluate" errors.
- A guide to using shadcn/ui with Krate.
- CI covers Node 24 and 26, and runs the install smoke test on Linux, macOS, Windows and Alpine.

### Krate Native (experimental)

Krate Native compiles a Krate app into a desktop app: the TSX UI runs in the system webview and
host code runs in the native process. Names and options may change between releases.

- `krate native init | check | dev | build | profile | package | sign | notarize | keygen`.
  `build` writes an app directory for the prebuilt shell; `build --release [--target os/arch,...]`
  links one executable per platform (`dist-native/<os>-<arch>/<productName>`, `report.json`) with
  only the SDK areas the app reaches, Go host code registered in process and the UI in an embedded
  archive. `--package` packages every target. `native.release.compile` and `native.release.pgo`
  work, and `krate native profile` collects a CPU profile.
- Host code in Go or marked TypeScript (`.host.ts` files, `// @host`, `@host` functions), called from the
  UI as async functions, streams and signals, on QuickJS in the shell, or in child processes on
  Node, Bun, Deno or (experimental) scriptc, with per-module islands. A release compiles each child
  into an executable under `host/` next to the app. `@build` and `//krate:build` functions run
  once during the build and their results are baked into the prerendered UI.
- The SDK (`@krate/app/<area>` in the UI and host code, `sdk/<area>` in Go): files, SQLite,
  key-value storage, secrets, network, windows, dialogs, clipboard, menus, tray, shortcuts,
  notifications and updates, under permissions that the build derives from the code, checks
  against the `native.permissions` allowlist (`KR7210`) and narrows per window.
- Packaging and updates: icons, `.app`, `.zip`, `.dmg`, MSIX, NSIS, `.syso` resources, `.deb`,
  `.rpm`, AppImage; code signing and notarization; an Ed25519-signed updater (`native.updater`,
  `@krate/app/updater`, the `updater` permission).
- New diagnostics `KR7200` to `KR7245`. Documentation under `/docs/native/`.

### Changed

- Updated scaffolded `AGENTS.md` templates (`create-krate-app`, `create-krate-docs`) to reflect
  that Krate lowers supported React source idioms (`useState`, `useEffect`, `className`, etc.) to
  signals with no React runtime, and to document `krate mcp install`.
- Faster production rebuilds of apps with server components. `krate build` keeps the check build of
  each `"use client"` component in `.krate/cache/build/chunks` and replays it while none of the files it
  read changed, and keeps precompressed `.br`/`.gz` files by content in `.krate/cache/precompress`. A
  page that names no metadata export no longer runs its module to resolve its layouts' metadata, and
  request-time pages no longer fetch client chunk texts that only the CSS pruning of static pages reads.
  On a 115-page app: cold build 118 s to 97 s, a rebuild after a one-word edit 118 s to 63 s, with the
  served files unchanged.
- Node memory: the API sidecar is one process by default (`ssr.nodeWorkers` was `min(NumCPU, 8)`).
  Every worker held its own copy of the routes, their packages and their connection pools, so an idle
  sidecar sat at several hundred MB. Set `ssr.nodeWorkers` to cluster CPU-bound routes.
- Node memory: production builds link the page server bundles and the Node API route bundles, so the
  app modules they share are emitted once as chunks (`_chunks/`) instead of inlined into every page and
  route. Each process loads a shared module once, and its module-level state (a database pool, a
  cache) has one instance per process instead of one per page or route, as in Next.js. A page whose
  build depends on per-page plugin output that a shared module would see differently (baked Go
  components, or a client boundary, file or package, whose stub for some export differs from another
  linked page's) stays self-contained. Set `KRATE_DEBUG_PAGE_LINK=1` to log why a page was not linked. `krate dev` is unchanged.
- Node memory: the in-memory ISR, PPR region and data caches are bounded by size as well as entry
  count. `ssr.cacheMemory` (MB, default 64 per process) splits half to pages and a quarter each to
  regions and the data cache; least-recently-used entries are evicted, and an entry larger than its
  share is not cached. Before, up to 512 pages, 512 regions and 1000 data entries were kept whatever
  their size.
- Node memory: under a memory limit (a container or a systemd `MemoryMax`; cgroup v2 or v1, read from
  the server's own cgroup up to the root), each Node process the server starts gets `--max-old-space-size` derived from it (60% of the limit split between the processes,
  at least 256 MB), so V8 collects garbage before the container is killed. `ssr.nodeHeapLimit` sets
  it in MB, `-1` turns it off, and a limit in `NODE_OPTIONS` wins.
- The Node and Bun API sidecars bound their route-file cache, which also cached misses and could
  grow without limit under a scanner requesting distinct paths.

- `create-krate-app` keeps its global CSS in `src/styles/global.css`, imported by `src/pages/_layout.tsx`, so it
  goes through Krate's CSS pipeline (Tailwind, minification, hashed names) instead of being served as-is from
  `public/`. The scaffold's favicon is a neutral placeholder, and `krate.config.ts` in both templates sets
  `viewTransitions: "auto"` with a comment on turning it off. `create-krate-docs` uses the default search engine
  (Pagefind in production builds) instead of docfind. The styling and config reference pages describe the
  global-stylesheet pattern and the View Transitions default.
- `krate build` checks client boundary chunks in fewer esbuild calls. When a page needs the exact check of a
  chunk from a code-split batch (its stateful hooks, the files it reads, its CSS classes), the check now joins
  the build round like the other client chunk jobs and runs in one unsplit batch with the others, instead of one
  esbuild call per chunk. On a 114-page app, 72 separate checks (87-103 s of esbuild CPU) became 3-6 batched
  calls plus 4-5 single ones (8-10 s); esbuild CPU fell about 40% and the build went from 110 s to 99 s.
- `@krate/base-docs-theme`: `DocsSearch` is a button that opens a modal search dialog instead of an
  inline box with a dropdown. The dialog highlights the query in titles and excerpts, shows each result's
  section and an excerpt around the first match, lists recently opened results when the query is empty,
  and fills the screen on phones. `mod+k` (or the configured `search.hotkey`) toggles it. It works on any
  page of the site, not only docs pages: where a page does not carry the search module's meta tag, the
  component reads it from `/docs/` (the new `docsUrl` prop). It is exported as
  `@krate/base-docs-theme/search` and brings its own stylesheet (`search.css`). Themes that styled the
  old `.krate-docs-search-input` or `.krate-docs-search-results` popover need updating.
- `@krate/base-docs-theme`: sidebar folders animate open and closed, and the toggle uses a chevron icon
  that rotates instead of a text character. A restored open or closed state does not animate on page
  load.

- `krate dev` rebuilds faster on a large app. The island chunks, the client boundary checks, the combined
  server render modules and each scanned file's Tailwind classes are kept between rebuilds and reused while
  the files they read have not changed. A page's server bundle is compiled as soon as the page is built
  (when its render modules are kept) instead of after every page, a rebuild prepares the async layouts up
  front and builds up to twice as many pages at once as it has cores, and the garbage collector's target is
  raised for the length of a rebuild (and the memory handed back after ten idle seconds). On an app with 52
  request-time pages and a workspace package, editing one page went from 9.7 s to 2.9 s, and editing a
  workspace file that 22 or 28 pages import from 12-13 s to 4.4 s. Production builds are unchanged.
  `KRATE_DEV_PROFILE=1` prints per-phase timings after each dev rebuild (and `KRATE_DEV_CPUPROFILE=<dir>`
  writes CPU, block and mutex profiles of it).
- KR8009 for a client component that pulls in Node built-ins is one error per island instead of one per
  file of the offending package (a database driver printed about 2,000 lines). It names the built-ins, how
  many imports there are, and the import chain from the component to the package that brought the Node-only
  code in (`components/editor.tsx -> components/markdown.tsx -> @acme/shared (package root) ->
  mongodb`), points at the import in project code that starts the chain, and hints at a browser-safe subpath or
  moving the code to the server. `--verbose` lists every import after the summary.

- `krate dev --port <n>` fails with a clear error when the port is busy, as `krate serve` and `krate start`
  do, instead of moving to another port. Without `--port` (the default 3000, or `devServer.port`) a busy
  port still moves to the next free one and the terminal names it. The dev sidecars (API, Go API, script
  compiler, SSR renderer) no longer sit on the ports next to the dev server's (`port + 1`, `+ 2`, `+ 3`,
  `+ 10`): they take a free loopback port the OS range leaves alone, so dev servers on neighbouring ports
  (3252, 3253, ...) no longer take each other's sidecar port and force a move. `krate serve` and `krate start`
  keep their derived ports.

- `redirect()` in a page now answers `307` (it was `302`) and the new `permanentRedirect()` answers `308`,
  as in Next.js, in `krate serve` and the Node server handler; API routes already answered `307` and
  now answer `308` for `permanentRedirect()`. Browsers treat 302 and 307 alike for GET, but a POST is now
  repeated against the new URL. Config `redirects` rules are unchanged (301/302 or `statusCode`).

- Tailwind: a project stylesheet with `@import "tailwindcss"` (or a v3 `@tailwind` directive) now turns
  Tailwind on, as in Tailwind v4, when `krate.config.ts` has no `tailwind.enabled`. Before, the import
  alone generated nothing, so an app scaffolded without a `tailwind` key (the native scaffold has none)
  shipped no preflight and no utilities: buttons kept the browser's bevelled default look and classes
  such as `gap-2` did nothing. `tailwind: { enabled: false }` still keeps it off.

- `krate serve`/`start` match routes and gzip responses faster. Route patterns are parsed once
  instead of on every request, the SSR page table is sorted by specificity once per manifest
  instead of per request, and a lookup that misses allocates nothing. Looking up a page among
  1,000 routes drops from about 1 ms to 7 us, and from 16 us to under 1 us with 20 routes.
  On-the-fly gzip reuses pooled `klauspost/compress` writers instead of allocating a new stdlib
  writer per response, so gzipping a 50 KB page takes about 89 us and 3 KB instead of 454 us
  and 815 KB.
- `trailingSlash: "never"` redirects like Next: `/x/` answers `308` (was `301`) with the root-relative
  `Location` `/x`, before config redirects and middleware run, for every path ending in a slash
  (`/api/*` and files included) and any method. It used to run behind the middleware, so with
  `GET /store/compare/` the middleware could serve the page at the slash URL, and `/dashboard/`
  reached a middleware redirect whose `callbackUrl` kept the slash. `krate serve`/`start` and the
  portable handler of the `node`, `vercel`, `netlify` and `cloudflare` bundles behave the same;
  `TestNextRoutingParity` pins it against Next 16.4.2. `"always"` (the default) is unchanged: `301`
  from the page handlers, after middleware and rewrites.
- `krate migrate nextjs` updates `package.json` by default (`--no-update-package` opts out;
  `--update-package` is accepted and does nothing): scripts, every `@krate/*` package the migrated
  code imports (including `@krate/auth`, `@krate/three` and `@krate/konva`), and the removal of `next`,
  `next-auth` and `@next/env` when no remaining file imports them (otherwise the importers are listed).
  `package.json` is backed up and no longer needs `--force`, and its key order is kept. The only manual
  item left for a typical app is the install command of the package manager, run in the pnpm workspace root.
  A release writes `^<version>` from a generated table of the packages' versions
  (`scripts/gen-krate-versions.mjs`, checked by `pnpm check:version`); a development build writes `link:`
  ranges to the Krate checkout it runs from, or `latest` with an info line.

- An API route whose bundled modules use a global the embedded runtime lacks without a feature check
  (`Buffer`, `__dirname`, `__filename`, `process.cwd()`, `process.nextTick`, parts of `Intl`, ...) is
  now served by the Node sidecar when `ssr.apiRuntime` is unset, in the route file or in any helper it
  imports. The build prints `api/x.ts -> Node (Buffer at src/server/y.ts:12)` for each moved route and
  no longer warns KR7160 for it; before, such a route returned 500 at run time. `krate serve` starts the
  Node API sidecar for an app that has such a route. With `ssr.apiRuntime: "quickjs"` or
  `export const runtime = "edge"` the same use is a KR7160 build error. Guarded uses
  (`typeof Buffer !== "undefined"`) keep the route embedded.
- `krate migrate nextjs` keeps `export const runtime = "nodejs" | "edge"` in API routes (it still drops
  it from pages) and no longer claims routes "already run on Node". It keeps `instrumentation.ts` and
  `instrumentation-*.ts` in place with `process.env.NEXT_RUNTIME` comparisons folded to constants; only
  `onRequestError` and `instrumentation-client` are manual items.
- `krate migrate nextjs` translates `has`/`missing` on redirects, rewrites and headers instead of
  refusing them, and writes `statusCode: 308` or `307` for Next's `permanent: true` or `false`. A
  redirect whose regex Go cannot run is written as a marked block at the start of the middleware
  function (a middleware is created when there is none) with an info line. The redirects of an app
  with `/store?vehicle=x`-style rules need no manual item.
- Serve behaviour of config rules, which affects existing apps:
  - Redirects keep the request's query string (`/old?a=1` goes to `/new?a=1`). A key the destination
    sets itself wins.
  - Redirects run before middleware and also answer `/api/*`; a middleware gate no longer hides them.
    Rewrites still run after middleware.
  - A `headers` rule wins over a header the handler set, such as the `Cache-Control` of a public file
    or a page. Krate's own immutable `Cache-Control` on content-hashed assets is kept.
  - A source containing `:`, `(` or `{` that never matched before now matches (`/:path*` in `headers`,
    `/store/:slug(regex)` in redirects).
  - The server handler of `krate deploy --target node` and the other server targets follows the same
    rules (sources, `has`/`missing`, `statusCode`, query passthrough, order, header precedence).
  - `krate deploy` writes `statusCode` to `vercel.json` and `_redirects`; rules with `has`/`missing`
    go to Vercel and are skipped, with a note, in `_redirects` and `_headers`.
- `krate migrate nextjs` carries computed `headers()` rules (`headers: securityHeaders`,
  `...buildCacheRules()`) and an env-built `images.remotePatterns` list into `krate.config.ts` as code,
  with the local imports, consts and statements they need, instead of dropping them with a manual item.
  Type-only imports, `import ... from 'next'` and `loadEnvConfig` (mapped to `envDir`) are left out.
  The new config is evaluated with the real loader and your environment: a rule that fails (a helper
  importing `next/server`, say) is commented out with the error and reported. An info line notes that
  Krate also sends HSTS when the headers set none; `images.remotePatterns` keeps `protocol`, `port`
  and `search`. A config with only static keys is written exactly as before, except that a static
  `remotePatterns` entry no longer loses its `protocol`, `port` and `search`.
- `krate migrate nextjs` keeps `NEXT_PUBLIC_` names in source and writes
  `envPrefix: ["KRATE_PUBLIC_", "NEXT_PUBLIC_"]` when the app reads them, instead of renaming every read
  to `KRATE_PUBLIC_`. It finds the definitions in the `envDir` that `loadEnvConfig` points at and in
  `.env.example`, and prints an info line (`defined in ../../.env.example: 4 of 4`) instead of the manual
  item. Destructuring `process.env` no longer needs a manual item either. Variables that only
  `next.config` `env` injects are still renamed to `KRATE_PUBLIC_`. The plan prints `info:` lines and
  the JSON report has an `info` list.

### Fixed

- Root-relative links in a content collection entry's `html` get the base path, as Markdown pages' links
  already did; only its images did.
- `krate serve` / `krate start`: a page built at an `/api` path (`src/pages/api.tsx`) is served at `/api/`
  when no API route answers it, and an app without any API backend answers other `/api/...` paths with its
  404 page; both got a 502 from an API sidecar that was never started.
- `@krate/base-docs-theme`: the phone table-of-contents bar kept `--toc-bar-height: 0px` in light mode, so
  "On this page" overlapped the content under 1024px. The light tokens are now declared on `:root` instead
  of `:root, :root[data-theme="light"]`, so the phone rule applies and a design system that maps `--krate-*`
  at `:root` is no longer outranked.
- Markdown footnote back links are named "Back to reference N" (`aria-label`) and their arrow is
  `aria-hidden`; the link's accessible name was the arrow character.
- CSS-signal tabs in a list with `aria-orientation="vertical"` move with Up and Down; the enhancer ignored
  both keys on every tab.
- Escape in a CSS-signal dialog returns focus to its trigger after a radio, checkbox or switch inside the
  dialog changed. The enhancer took any checked input in the scope for the one that opened it (and fired
  `krateopenchange` for it), so focus fell to the page.
- The built-in `Icon` type accepts `size` (a number or a string), which the compiler already expands to
  `width` and `height`; `krate typecheck` reported TS2322 for `<Icon name="..." size={20} />`.
- `SyntaxHighlight` and `Code` wrap every line in `<span class="line">` whenever `highlight` is set, also
  when it marks no line (`highlight=""`, `"0"`, a line past the end); before, only a spec that matched a line
  added the wrappers, and a `SyntaxHighlight` written directly in a page ignored `highlight` altogether.
- A component that changed a module variable while rendering (`var seq = 0; function Item() { ... ++seq ... }`)
  rendered the same value in every instance at build time, with no diagnostic. The build now warns with KR8362
  and points to `useId()`; changes in event handlers and effects are not reported.

- A module constant whose initializer called a function of its module (`const rows = Array.from({ length: 3 },
  (_, i) => row(i))`) was not evaluated: the page rendered an empty slot and shipped the runtime, and the same
  constant imported into another module failed the build with KR8352 (`unresolved identifier row`). Module
  functions are now callable from module constant initializers at build time.

- A component rendered at build time received a single text child (`<T>Save changes</T>`) as an object, so
  `typeof props.children === "string"` was false and the text could not become an attribute. As in React, a single
  text child is now a string.

- A boolean attribute set to the empty string (`inert=""`, or `{...{ inert: "" }}` for an attribute TSX does not
  type) was left out of the HTML with no diagnostic. As in React 19 an empty string is false for these, so the
  output is unchanged, but the build now warns with KR8361 and suggests `inert` or `inert={true}`.

- A JSX element with the same attribute twice (`<div class="a" class="b">`) kept both in the HTML, so the browser
  used the first. The later attribute now wins, as in React, and the build warns with KR8359 (TypeScript's
  TS17001).

- In a component rendered at build time, `props.x` for a prop the caller left out read a local variable named `x`
  (`var className = "a " + (props.className || "")` rendered `class="a a "`). As documented, an omitted prop is
  `undefined`; the component's folded locals no longer leak into its `props` object.

- A value of a component without state that formats with `Intl` (`Intl.DateTimeFormat`, `Intl.NumberFormat`) or a
  locale or time zone the build does not model (`toLocaleDateString("en-GB")`) rendered empty and made the page
  ship the runtime, with no diagnostic. The build now warns with KR8358, naming the expression and suggesting
  the formats it evaluates.

- A page or component with no state that read the build clock or `Math.random()` (`{new Date().getFullYear()}`,
  `{Date.now()}`) hydrated to compute the value again, shipping the runtime to a page with nothing interactive on
  it. As documented, the build-time value is final in a component that ships no code, so it now stays static.

- A `<Slot>` whose child is a component that does not forward its props (`<Slot aria-describedby="tip"><Button /></Slot>`)
  lost the Slot's attributes in the static HTML, while the client `Slot` sets them on the child's root element.
  The build now adds the Slot's attributes the root lacks, and its class tokens, to that root element.

- `Math.atan2`, `Math.atan`, `Math.hypot`, `Math.asin`, `Math.acos`, the hyperbolic functions, `Math.expm1`,
  `Math.log1p`, `Math.fround`, `Math.clz32` and `Math.imul` were not evaluated at build time, so a static
  page that used one rendered an empty slot and shipped the runtime to fill it in. They now fold like
  `Math.sqrt`.

- A CSS-signal scope root rendered as a static member of another component (`Stepper.Wizard = Wizard`, used
  as `<Stepper.Wizard>`) gives its controller radios and its parts' trigger labels the same ids; the labels
  took the tag name and pointed at no radio.
- Pages generated from `generateStaticParams` get their CSS-signal output: the rules in the page stylesheet,
  the ARIA script, and wired triggers and panels. A page whose own body declared a scope rendered plain
  labels and always-visible panels, and the rules and script were missing on every such page.
- CSS-signal triggers and panels spread in the rows of a `.map()` over a build-time array, in the component
  that declares the scope, are unrolled; they failed with "the state is rendered as text". Rows of a list that
  changes in the browser fail with an error that says so, instead of a row template that reads the handle.
  A panel of phrasing content (`<span>`) gets a `<span>` wrapper, so a panel inside a `<p>` stays valid HTML.
- CSS-signal options: a component's `value` prop inside a scope root (`<Field value="Editor">` in a
  `<Dialog.Content>`) no longer adds an option; only the root's parts do. Options a scope declares
  (`createCSSGroup(null, { options: ['on'] })`) are kept when the call site has part values, and literal
  `trigger('on')`/`panel('on')` arguments in a part count as options, so such a dialog no longer loses its
  open option.
- A component that wraps a CSS-signal root around its children (`<Tabs>{props.children}</Tabs>`) provides the
  root's scope to the parts its caller passes, which failed with "CSS scope helper spread ... is not bound to
  a scope handle". A component that wraps a part (`<Tabs.Trigger value={props.value}>`) is wired to the root
  it is placed under; it rendered a plain button before.
- A part assigned from another module of a package (`AlertDialog.Title = DialogTitle`) is a part whatever
  order the package's barrel lists the modules in. Listing the borrowing module first made its parts
  external React islands (KR8009 asking for Preact).
- A component imported from a package under a built-in tag name (`import { Link } from "@acme/ui"`) renders
  the package's component instead of Krate's `<Link>`. A project import already did; `Link`, `Image`, `Icon`
  and the other built-ins imported from `@krate/runtime` stay built-ins.
- A `createContext` provider rendered by a component of a module that is not the page passes its value to
  the parts placed inside it: `<Menu id="a"><Menu.Trigger/></Menu>` in a helper no longer gives the trigger
  the context's default.
- A scope component (Tabs, Dialog, ...) rendered by a helper that another build-time component renders no
  longer fails with KR8321 `<TabsCtx.Provider> does not resolve to a component`: a local helper of a package
  component, a package component rendered from a local module that is not a page, and wrappers two packages
  deep.
- The parts of a compound component answer to an aliased or namespace import: `import { Tabs as KTabs }`
  then `<KTabs.List>`, and `import * as K from '@krate/components/tooltip'` then `<K.Tooltip.Trigger>`, no
  longer fail with KR8321. A scope component rendered under an alias from a build-time component keeps its
  scope (no KR8321 for `<DialogCtx.Provider>`), and its trigger labels point at the instance's controls.
- A tag or constant no longer resolves to another module's declaration of the same name. Modules reached
  through `export *` (component packages such as `@krate/components`) now take part in the private renaming
  that keeps a page's modules apart, and so do the page's own top-level names. A package whose `Tabs` copies
  the library's no longer fails with "CSS scope helper spread ... not bound" once a page imports
  `@krate/components`; a page `export default function Table()` renders the page instead of the library
  `Table`; an alias export (`export { LocalDialog as Dialog }`) is no longer replaced by a library `Dialog`;
  and a page constant no longer replaces a same-named constant that a component imports.
- JSX held in a component's top-level `var` (`var inner = <span>{props.children}</span>`) renders at build
  time, as a `const` already did; inside an element with an event handler it rendered an empty slot that
  hydration never filled. A client component whose hydration code folds away entirely (its handler props
  were not passed) no longer ships an empty page script.
- A guard on a prop the caller passed as JSX (`{props.icon ? <i>{props.icon}</i> : null}`) folds at build time
  in a component that has an event handler anywhere; it rendered an empty slot instead.
- A component reached through a table entry renders at build time: a member tag (`<b.component />` in a
  `.map()` row), a row local (`var Block = e.component; return <Block />`, with `var`, `let` or `const`) and a
  component-body constant (`const B = registry[0].component; <B />`) rendered an empty slot, and a tag looked
  up by a signal (`views[kind()]`) had no server markup. A component is now one value at build time, wherever
  it is read from, and a CSS-signal component reached this way keeps its scope.
- A component that spreads its props into another (`<Control {...props} />`) and is itself a child of a wrapper
  component (`<Field><Select ... /></Field>`) forwards its own children. It forwarded the wrapper's, so the
  build failed with "recursive component <Select>" (an earlier release hung) where passing the props one by
  one built.
- A component that passes its `{props.children}` two components deep (`<Box><Box>{props.children}</Box></Box>`,
  or into `<Dialog><Dialog.Content>`) renders them; they were dropped, or left a `<!--__children__-->` comment
  in the page.
- Values written inline in a prop render at build time like the same values in a module constant: an array
  holding JSX passed to an interactive component (`groups={[{ items: [{ icon: <FileIcon /> }] }]}`) rendered
  an empty list slot; a component in such an array rendered from a local (`const Glyph = it.glyph; <Glyph />`)
  failed with KR8352; and an inline function prop called in an attribute (`href={(page) => "/p/" + page}`)
  left the attribute to hydration, with no `href` in the HTML.
- A built-in `<Icon>` written in a JSX prop (`icon={<Icon name="tabler:x" />}`), or in an inline array or object
  passed as a prop, compiles to SVG; it rendered an empty slot that hydration did not fill either.
- A component given component children no longer ships a script when nothing it renders hydrates: a class
  computed by a module helper from the whole props object (`class={buttonClass(props)}`) folds at build time
  instead of becoming a hydrated attribute, and a wrapper's locals (`var baseId = props.id || "hero"`) are no
  longer replayed in a mount-only script because a static child component was counted as hydrating.
- JSX passed in a prop (`icon={<FolderIcon />}`, `footer={<Button>Save</Button>}`) to a component that also
  takes component children renders in place when it holds only markup, literals and components; it became a
  hydrated client slot, so the page shipped the runtime and a props registration.
- A module imported by several hydrated components is one module on the page: its top-level `let`/`var`
  state, and the helpers that read it, are declared once in the page script. Each component's scope held its
  own copy of the module, so the components kept separate state (two components tracking open layers
  disagreed about which one was on top) and the page shipped the helpers once per component. A page with a
  `lazy()` component keeps a copy per component.
- A page that imports one component from a `sideEffects` package whose barrel also re-exports a registry of
  every component links only the CSS of what it renders. A local or parameter named like one of the
  registry's exports (`sections`, `items`) counted as a use of it, so the registry ran and every component's
  stylesheet shipped.
- `<a {...rest} />` in a component given component children (`<Link href="/a"><Badge /></Link>`) renders
  those children; it rendered an empty element, though element and text children already came through.
- A context value held in a local (`const group = NavCtx.useContext()`) under a provider whose value is known at
  build time, or with no provider, folds like a constant: in a component given component children its reads
  became hydrated bindings and the page shipped the runtime.
- `{props.children || "Copy"}` in a hydrated component renders the children it was given into the HTML; it
  left an empty slot.
- Fenced code in a page-level `.md` or `.mdx` file renders as static highlighted HTML, as in a content
  collection entry; it rendered the `<Code>` component, whose copy button made the page ship the runtime.
  Write `<Code>` in MDX for a block with a copy button.
- An `onMount` hook component inside JSX held in a local never ran when the local was returned bare
  (`return control`) or passed as a component's children (`<Field>{control}</Field>`): the JSX was rendered
  as a build-time value, so the page shipped no script. Such a local is now built like the same JSX
  written in place, and its components hydrate.
- Windows: npm packages installed by pnpm failed to bundle with `Could not resolve` for their own
  dependencies. pnpm links `node_modules` with NTFS junctions, and since Go 1.23 `os.Lstat` no longer reports
  a junction as a symlink and `filepath.EvalSymlinks` no longer follows it, so esbuild and Krate's resolver
  looked for a package's dependencies in the app's top-level `node_modules`. The compiler and the native
  shell modules set `godebug winsymlink=0` (and `winreadlinkvolume=0`) in `go.mod`, and every main package
  Krate generates (Go host, release shell, dev shell with plugins) carries the same `//go:debug` lines. The
  native `fs` scope now also follows a junction when checking that a path stays inside an allowed root.
- A client package that could not be bundled for the browser because one of its own dependencies was
  missing was reported under the page's first package import. The error now names the package and file
  holding the failing import (`cannot bundle "@codemirror/language" ... Could not resolve "@lezer/common"
  (imported by node_modules/@codemirror/language/dist/index.js)`) and points at the page import of that
  package.
- A cleanup registered from `onMount` in a layout ran on every soft navigation that kept the layout
  mounted: the mount callback ran after the layout's route scope had closed. The scope is now captured
  when `onMount` is called.
- API routes served by a sidecar (Node, Go, scriptc, `api.sidecar`) and `devServer.proxy` backends no
  longer see the proxy address twice at the end of `X-Forwarded-For`. The server appended the peer, and
  the sidecar proxy appended it again, so behind one trusted proxy a handler that read the entry one
  hop from the right (as `server.trustedProxies` describes) got the proxy instead of the client, and
  every visitor looked like one address to per-IP rate limits.
- MCP: tool results always send `structuredContent` as an object. `list_routes` and `search_docs` sent
  arrays, which Claude Code rejects, so both tools failed on every call there. `krate.config.*`,
  `tsconfig.json` and relative `extends` files are reloaded after they change, so `build`, `check` and
  `get_config` no longer use the config from when the server started; a config that fails to load
  keeps the last good one and says so. `search_docs` with `full: true` is bounded (it could return
  over 100K characters). `batch_edit` applies several edits to one file in order instead of refusing.
  `why_hydrated` no longer suggests `client:visible` for Krate components, which it does not defer
  (KR8012).

- `krate dev` no longer grows by about 100 MB with every full rebuild. The per-program state of the
  build (transform locks, deferred content inlining, `<Icon>` and `<Image>` diagnostics) kept every AST
  the server had parsed, so a dev server that rebuilt often reached many gigabytes. It now keeps only
  the programs still in the module cache: 30 forced full rebuilds of a 66-file app went from 227 MB to
  3.6 GB before and stay near 300 MB now.
- The dev watcher ignores changes to git-ignored files and directories that no build imports. An API
  route that wrote its audit log and a video job's progress `.json` and `.ts` segments into a
  git-ignored `data/` directory set off a full rebuild every few seconds (the live-reloaded page called
  the API again).
- A keyed list of client islands keeps each row's state across `router.refresh()` (and any same-page
  swap): the server writes an island's React `key` into its marker and the router pairs keyed islands by
  key, not by position. Before, deleting the first row of an admin review list handed its optimistic
  "hidden" state to the next row, so that row vanished too.
- CSS signals: the destructured form (`const [size, setSize] = createCSSChoice(...)`, and the same for
  `createCSSRange`, `createCSSToggle`, `createCSSFlags`, `createCSSGroup`) no longer leaves a
  `createCSS*(...)` call in the page script. Like the handle form it now compiles to zero client JS
  when every use is a literal `onClick` setter or a `showIf`/text read; a use that cannot be lowered is
  still a build error that names the reason. The `CSSScope` and `CSSFlagsScope` types now declare the
  `.is()` / `.on()` / `.off()` helpers the compiler and the docs already support.
- A Krate-native context value that is an object works in the browser. `<Ctx.Provider value={{ count,
  setCount }}>` and a value built by a hook (`value={useCounter()}`) keep their signal getters as getters
  (they were called, so the consumer's `count()` threw `n.count is not a function`), and a consumer that
  destructures the value (`const { count, setCount } = Ctx.useContext()`) or reads a member of it follows
  the provider instead of reading the context default.
- A Krate-native context read held in a local (`const density = Ctx.useContext()`) is live in every
  expression, not only a plain text child: `class={"cx-" + density}`, template literals and conditions
  rendered the getter's source (`cx-()=>r()`) or compared the getter itself, and never updated. The local
  is now a derived getter and its reads are calls, as in the React lowering. CSS scope contexts
  (`createScope`) are unchanged.
- `createResource(id, fetcher)` with a bare signal getter as its source refetches when the signal
  changes, like `createResource(() => id(), fetcher)`. The compiler called the getter once and froze the
  first value.
- Regression test for a derived local function (`const total = () => items().reduce(...)`, and the
  function declaration form) staying live in a text binding.

- A page that imports a module and its own source with `?raw` (`import Demo from './demo'` plus
  `import src from './demo.tsx?raw'`) no longer loses the stylesheets of that module and of the
  side-effect-free package components it imports. The raw import was recorded under the module's own
  path and shadowed the real module when unused package CSS was pruned.
- `toast()` is styled without a `<Toast>` on the page: `@krate/components` now imports the toast
  stylesheet from `toast-api`, where `toast()` lives, instead of only from the `<Toast>` module.
- Client-side navigation: server content inside a client component lost on a same-page swap. When the swap kept a
  client island (a table, say) and its new markup sat in a different number of elements than the old, the new
  island's server children (a `<Button asChild><Link>` in a cell) were read after the swap had moved their markup
  and found nothing, so the island re-rendered with an empty slot. The slots of a paired island are now read
  before the swap runs.

- Tailwind: `--value([duration])` in an `@utility` (used by `tw-animate-css` for `animation-duration-*` and
  `delay-*`) no longer prints an "unknown type" warning. Like Tailwind, `duration` is a valid type name that is
  only selected by an explicit `[duration:...]` hint; a bare `[400ms]` is served by the `[*]` fallback.

- A dynamic route with `export const dynamicParams = false` and `generateStaticParams` answered 404 for every
  param when the page is async and a layout above it reads `cookies()` or `headers()`. Two causes. A
  `generateStaticParams` written as `export const generateStaticParams = () => ...` was not recognised, so no
  page was built and the template was dropped. And a page that cannot be prerendered kept no params: its server
  route rendered with empty params. The listed params now stay server routes that carry their params (in
  `krate serve`, the dev server, the Node sidecar and the serverless targets) and other params 404, as in Next.js.
  A closed route with no `generateStaticParams` is a build error (`KR7148`) instead of a silent 404.
- `<div innerHTML={html} />` and `<p textContent={text} />` on an intrinsic element set the content in the static
  page, in build-time rendering and in the browser (an `innerHTML` that reads state is re-applied), instead of
  printing an `innerHTML="..."` attribute or dropping the value. They match `dangerouslySetInnerHTML={{ __html }}`
  and a single `{text}` child; an element that also has children fails with KR8032. On a component both stay
  ordinary props.
- JSX held in a module constant's array (`STEPS = [{ facts: [<>a <b>b</b></>] }]`) and passed through a mapped
  component prop (`<Step facts={s.facts}/>` into a component that maps it to `<li>{f}</li>`) renders instead of
  failing with KR8352 "cannot evaluate `f`: JSX element kept as source".
- With `trailingSlash: "never"`, the URLs in `llms.txt`, `llms-full.txt`, the docs feeds, `sitemap.xml` and the
  canonical / `og:url` tags no longer end in `/` (the site root keeps it).
- A component picked from a table at run time renders and ships its helper components. `const View =
  views[kind]` with `<View/>` (and `const views = { a: A, b: B }`) lowers to a conditional over the
  components the table holds, so each branch's body and the helpers it uses (a same-module `<Frame>`) reach the
  page script instead of failing with "Frame is not defined" or KR8320. In list rows, `<item.view/>` and
  `const View = item.view; <View/>` now render the row's component; the member tag was emitted as the string
  `"item.view"` and the local was dropped.
- `generateStaticParams` evaluates a page module that builds JSX when it loads (a module-level const holding
  JSX, or a data module whose consts hold JSX) instead of failing with "React is not defined". The build-time
  endpoint bundle for `pages/` API files uses the same JSX runtime.
- A prerendered dynamic route with `generateStaticParams` no longer writes its `[param]` template page next to
  the expanded pages (`dist/compare/[item]/index.html` with an empty title). Nothing serves it at request time,
  so unknown params 404 like `dynamicParams = false`. SSR/ISR/streaming routes, routes with an explicit
  `export const dynamicParams = true`, routes without `generateStaticParams` and dev builds keep it.
- A named import of a missing export from a project module (`import { missingName } from "./data"`, or through a
  tsconfig alias) is a build error, KR7128, with a did-you-mean hint, instead of an undefined binding that fails in
  the browser. Type exports count, `export *` is followed, and modules the build cannot enumerate (CommonJS,
  ambient declarations, `export *` from a package) are skipped.
- Data with JSX in some fields no longer hides its other fields from the build. A module constant such as
  `[{ id, name, icon: <svg/> }]` (imported from another module too) used to be skipped whole, so
  `<title>{items.find(...).name}</title>` failed with KR8353 and `{item.name}` rendered empty until
  hydration. The plain fields now fold, `{item.icon}` renders its markup where the component is static,
  and a component with state passed such data (`<Picker rows={items} />`) renders its rows in the first
  HTML while the client keeps the original expression.
- Object identity holds while rendering lists at build time. `items.map((item) => <a class={item ===
  current ? "on" : ""}>)` with `current = items.find(...)` used to compare a fresh copy of each element
  and never matched, for a component with state and for the page root, for a `useState` array read twice,
  for `find` inside the callback and for arrays passed to a child component. Elements substituted into a
  row now evaluate to the original object.
- A signal read through a plain local function now stays reactive. `const cur = () => list[n()]` and
  `const cls = (i) => (n() === i ? "on" : "")` used as `{cur().label}` or `class={cls(i)}` used to
  freeze at their build-time value; the compiler now looks through unshadowed local arrow and
  function declarations (transitively) and keeps the binding. A local function that reads no signal
  still folds into static HTML.
- Reactive text inside another component's children now updates. In
  `<Panel>{open() ? "Open" : "Closed"}</Panel>`, where `Panel` is a stateless component, only the
  attributes in the children were bound; text and expression children now bind too, for every
  copy of the children the component renders.
- A component that gets its state from a project hook now hydrates. A function that creates state
  (`createSignal`, `createMemo`, `createEffect`, `createResource`, ... in its body or in a hook it
  calls), defined in the component's module or imported, makes the components that call it client
  components: the hook and its helpers ship with them, the getters it returns are reactive (an object
  `{ on, toggle }` or an array `[on, toggle]`, also through another hook), and the server HTML holds the
  hook's initial values when the build can compute them. It used to be rendered at build time and failed
  with KR8352 "unresolved identifier createSignal" (React source) or shipped dead bindings (Krate-native).
  In a Krate-native module a hook's top-level `return` now hands back the getters it created instead of
  their current values. See Core concepts > Reactivity.
- `"use client"` on a page without server components now has a meaning: a component of such a module
  (and the components it renders) is built as a client component, so what the build cannot evaluate
  (`window.innerWidth`, `localStorage`) is bound when the page hydrates instead of failing the build with
  KR8352. A component the build can fully render still ships no JavaScript. See Async Server Components.
- CSS pruning no longer drops rules of an island that appear only after interaction. Every class of a CSS
  module that a package island imports is kept (before, a panel opened by a click lost its base rules while
  its `:hover` rule survived). Pruning is now per class: a class's base, pseudo-class and compound rules, also
  inside `@media` and `@supports`, are kept or dropped together. Modules only build-time components use are
  still pruned.
- Docs plugin: generated docs pages can use the app's root layout. A new `rootLayout: true` option wraps
  every generated page (tag and category pages too) in `pagesDir/_layout.*`, outside the theme's layout, so
  the app's fonts, global CSS, `<html lang>` and `<body>` attributes and metadata apply, with one `<html>` and
  one `<body>` in the output. Default stays `false`. See guides/customizing-docs.
- Docs plugin: relative imports in a docs `.mdx` (or `.md`) file, in `import`, `export ... from` and
  `import()`, resolve from the content file's own directory instead of `.krate/gen/docs/<route dir>`, so
  `import Card from "../../components/card"` no longer works at one depth and fails at another. Aliases,
  packages and URLs are left as written.
- Docs plugin colour mode: new `defaultTheme` (`"light"`, `"dark"` or `"system"`, default `"system"`) is used
  when no choice is stored, and `themeScript: false` turns the pre-paint script off for themes that manage
  the mode themselves. The settings reach the theme as `props.colorMode`; `@krate/base-docs-theme`'s toggle,
  layout and `ThemePrePaint` (new `defaultTheme` and `enabled` props, `site.defaultTheme`/`site.themePrePaint`)
  follow them. A script marked `data-krate-once` is kept once per page, so the plugin's script and a root
  layout's `ThemePrePaint` no longer both run. `HomeLayout`'s toggle now also uses `site.themeStorageKey`.
- Build-time evaluation runs statements that build up a value in a component body, not only expressions:
  a loop that groups pages with `find` and `push`, `switch` inside loops, `break`/`continue` (labelled too),
  nested loops, `let` reassignment, `Map`/`Set` building, and `push`/`pop`/`shift`/`unshift`/`splice`/`sort`/
  `reverse`/index assignment/`delete` on arrays and objects the component creates, including pushing
  objects, arrays and JSX. Mutation follows JS aliasing (`let g = groups.find(...)` then `g.items.push(...)`
  changes the element of `groups`). Before, such a value was left unknown, so a component with state
  rendered it empty until hydration and one without state failed with `KR8352`. A module constant, or a
  prop that came from one, is copied the first time a component changes it, so one page's change never
  reaches another page's render. The limit is 100000 loop iterations per component (it was 1000 for
  components with state), and a statement the build cannot run now says why in a `KR8356` warning (naming the
  statement and the reason) instead of silently deferring to the browser. `sort()` and `reverse()` called as
  statements in a component without state now change the array, as in JS, instead of returning an unused copy.
- Build-time component folding and module-constant resolution are now deterministic across clean builds:
  stateless components that compute chained locals via module-level helper functions fold in declaration
  order with full builder hooks instead of random map iteration (eliminating intermittent `KR8352`
  "unresolved identifier" errors across multi-page docs builds); mutually referencing module constants
  evaluate in sorted key order without caching cycle-poisoned intermediate results; component locals
  always shadow same-named module constants; entry-module constants win on cross-module collisions; and
  cross-module context lowering and external-island scope bridging use copy-on-write AST cloning so
  shared cached ASTs are never mutated across concurrent page builds.
- `krate migrate nextjs` now translates `output: 'export'` to `output: "static"` in `krate.config.ts`
  and migrates static GET-only route handlers (under `output: 'export'` or with
  `export const dynamic = "force-static"`) directly to build-time static routes at their original URL
  (`src/pages/**/route.*` for routes outside `app/api`, `src/api/**` under `app/api`) with no `/api/`
  rewrite while keeping `generateStaticParams` and leaving request-time route handlers unchanged.
- Metadata routes (`sitemap.ts`, `robots.ts`, `manifest.ts`, `opengraph-image.tsx`, `twitter-image.tsx`)
  and `generateStaticParams` / prerendered endpoints now execute with `process.cwd()` set to the project
  root instead of `src/pages/`, run after `BeforeBuild` and `prepareContent()` so `krate/content` and
  generated pages are available, allow dynamic image routes to supply their own `generateStaticParams()`,
  recognize root-level route-group convention files in plugin override checks, and diagnose per-request
  metadata routes (`force-dynamic` / `revalidate`) under `output: "static"`.
- Build-time evaluation now supports JavaScript regular expressions (literals and `new RegExp(...)`),
  stored in locals, module constants, or objects and used with `exec`, `test`, `lastIndex`,
  `String.prototype.match`, `matchAll`, `replace`, `replaceAll` (string and callback replacers),
  `search`, and `split` (including match arrays with `index`, `input`, `groups`, and `indices`),
  evaluated through a pooled embedded QuickJS VM so stateless components that tokenize or format
  strings with regexes bake directly to static HTML with zero client JS.
- Dynamic-route pages with `generateStaticParams` that destructure `{ params }` (or nested/renamed/plain
  props forms) and index module-level data (`const { slug } = params; const [first] = DATA[slug]`,
  `DATA[params.slug]`, `DATA[slug].title`, or nested object destructuring) now fold those locals at build
  time and promote to static HTML with zero client JS instead of emitting empty hydration slots. When a
  dynamic-route page genuinely needs client hydration and references its route params, the page scope now
  binds `params` (concrete values for `generateStaticParams` pages, or `window.__KRATE_PARAMS__ || {}`
  for dynamic templates) instead of throwing `ReferenceError: params is not defined`.
- A stateless client component with a `useRef` local and a DOM ref or event handler no longer drops its
  ref variable declaration during static-promotion checks (which threw `ReferenceError` at hydration
  both when rendered directly and inside mapped lists). Signal-less wrapper components with destructured
  props that wrap a hydrating child component now also keep their call-site props and folded locals when
  building that child's slots, so mapped row props render statically instead of emitting empty `KR8011`
  placeholders.
- `openGraph` and `twitter` metadata without their own title now take the resolved top-level title
  (after `title.template`), as Next.js does: a page `title: "Home page"` under a layout
  `openGraph: { siteName }` gets `og:title` and `twitter:title` instead of none. `twitter` follows
  `openGraph`'s title and description first. Static and SSR pages agree.
- A component that hydrates on the client and renders a same-module component from a text, conditional or
  list expression no longer throws `<Name> is not defined` in the browser. The component's declaration is
  now emitted into the client chunk, including a recursive component that renders itself (for example a
  tree that maps nested items to itself).
- MDX: a component's closing tag on the line right after a paragraph (`<Note>`, text, `</Note>`) no
  longer lands inside the paragraph and fails with "closing Note tag does not match opening p"; a
  component tag alone on its line ends the paragraph, as in MDX. Inline tags (`see <Badge>x` with the
  closing tag on the next line) are unchanged.
- Docs: table-of-contents entries carry an `html` field (sanitized inline `code`, `em`, `strong`, `kbd`,
  `sub`, `sup`, `s`) next to the plain `title`, and the default theme renders it, so inline code and
  emphasis in a heading keep their formatting in the TOC.
- Docs: a page named `template`, `loading`, `error`, `404`, `not-found`, `500`, `403`, `401`,
  `forbidden`, `unauthorized` or starting with `_` (for example `cli/template.mdx`) no longer turns into
  a route template or segment page that makes its sibling pages render as it; it is generated as
  `<route>/index.tsx` and keeps its URL. The reserved names are shared with the build.
- Docs: a folder section is titled from its index page (`sidebar.label`, else `title`) and positioned by
  its `sidebar.order` / `order` among the sibling pages, as the contributing guide documents. Sites that set
  neither keep the old title and alphabetical order.
- Docs: prev/next links follow the sidebar order, including a `sidebar` array or `{ from: "file" }`
  override; pages outside the sidebar get none. `currentPath` is the page path without `index`.
- Docs: sidebar, prev/next, breadcrumb and language/version switcher URLs honour `trailingSlash: "never"`,
  and the active-link match ignores a trailing-slash difference.
- `krate migrate nextjs`: Next private folders (`app/x/_components`) are migrated as ordinary modules
  under `src/migrated/app/`, with the imports of pages and layouts rewritten; files in them named
  `page`, `layout` or `route` no longer become routes, and the "private segment" manual item is gone.
- `krate migrate nextjs`: `next/font/google` now emits `@import` lines first, converts `Noto_Sans_Display`
  to `Noto Sans Display` (CSS and URL), honours `variable`, `weight`, `style`, `display` and `fallback`, and
  says plainly that the fonts load from fonts.googleapis.com at runtime.
- `krate migrate nextjs`: a `start` script of `serve out` (or `npx serve ./out`) is rewritten to
  `krate serve` and noted in the report.
- A list key that is a DOM node or another object (`key={someJSX}`) no longer becomes
  `[object HTMLSpanElement]` for every row. Object keys are matched by identity, so rows stay distinct and
  keep their state across updates, and one console error says to use a string or number.
- Tailwind now emits utilities written in project files outside `src/` (a top-level `components/`
  folder imported through a `@/*` alias, for example): with no `content`/`scanDirs`, the modules the
  build compiles are scanned too, in `krate dev` rebuilds as well. `@source` globs (`dir/**/*.tsx`)
  also work in `@import "tailwindcss" source(...)`.
- An island on the React compatibility path no longer throws `ReferenceError` for values used only in its
  props: `<Chart data={loadRows()} />` now imports `loadRows` into the island chunk (it used to keep
  only imports used as JSX tags). KR8302 now also covers `@/` and `~/` alias imports.
- CSS modules imported through a tsconfig `paths` alias (`import s from "@/components/box.module.css"`)
  now get their classes applied: the page no longer throws `ReferenceError: s is not defined` (KR8352 on
  larger sites), and server bundles no longer fail with "cannot resolve CSS module". A client chunk
  that imports a CSS module also no longer fails with esbuild's "without an output path configured"
  message when it is rebuilt alone, so the chunk's real error surfaces.
- Docs search with Pagefind: result titles and excerpts kept the page's HTML entities, so code in an
  excerpt read `&lt;Link href&gt;` instead of `<Link href>`.

- `krate dev`: after the first edit, a change to a client component reached the server HTML but not its
  island chunk, which kept the old code under the same name, so the page hydrated old code over new markup
  with nothing in the console or the overlay (0.5.0-rc.14). The client boundary check builds are run in
  batches, and a batched build's metafile has no inputs, so each kept check recorded no file stamps and
  was reused for good; nothing then registered the island again and its chunk was not written. Each check
  now records the files in its own import graph, and a kept check with no recorded file is never reused. The
  stylesheets islands import through Krate's own plugin are stamped too.
- `krate build` run while `krate dev` is running in the same app no longer breaks the dev server. Dev wrote
  and served `dist/`, so the build replaced the vendor and island chunks the dev pages' import map named and
  every island failed with "Failed to fetch dynamically imported module", with nothing in the overlay or the
  log saying why. Dev now writes and serves `.krate/dev-out` (as `next dev` uses `.next/dev`); `build`,
  `start`, `serve` and the deploy adapters keep using `outDir`, and a dev rebuild never touches it.
- Routes rank the way Next.js ranks them in every host. A request-time dynamic page (an async `[slug].tsx`) no
  longer answers a URL that a prerendered page owns: `about.tsx` beside `(site)/[slug].tsx` served
  `catch-all about`, and `blog/new.tsx`, a static `shop/index.tsx` next to `shop/[[...filter]].tsx` and a
  `generateStaticParams` page next to a request-time `[...rest]` were shadowed the same way. The order is an
  exact static path, then `[param]`, then `[...catchAll]`, then `[[...optional]]`, and a static `shop` now
  outranks `shop/[[...filter]]` (the longer pattern used to win). `krate start`, `krate serve`, `krate dev` and
  the Node, Netlify and Cloudflare handler apply it; the Vercel function now carries the prerendered pages a
  request-time route would otherwise capture, because Vercel sends that route's glob to the function before its
  filesystem.

- With `ssr.apiRuntime: "deno"` the API sidecar no longer restarts every two seconds. Its check that the
  Krate host is still alive (`process.kill(pid, 0)`) needs `--allow-run`, which the sidecar does not have, and
  the refused check was taken for a dead host, so the sidecar exited and requests in the restart gap answered
  502. Only a missing process (`ESRCH`) ends the sidecar now; a check that cannot run stops the watch.

- The Node, Bun and Deno API sidecar no longer exits when a route leaves an error behind outside its own promise
  chain. A route that started a promise nobody awaited and that rejected, or threw from a timer or callback,
  ended the sidecar process (or one cluster worker), and the API routes answered 503 until the host restarted
  it. It now follows the SSR renderer's policy: the error is logged with the request's method and path and the
  sidecar keeps serving; an uncaught exception outside any request still exits. Under Bun an unhandled rejection
  is logged without the request.

- Cookie values read the same everywhere. `request.cookies` in the Node, Bun and Deno API and middleware sidecars,
  in a migrated Next middleware and the dynamic metadata routes returned the raw header value, so a cookie that
  `cookies().set("ui", "mode=light&nav=open")` wrote percent-encoded read back as `mode%3Dlight%26nav%3Dopen` (and a
  quoted one with its quotes) there, while server components, actions and the embedded runtime returned the decoded
  `mode=light&nav=open`, as Next.js does. A cookie sent on more than one `Cookie` header line lost every line but
  the first when the request went to the SSR renderer; the lines are now joined as one cookie list. A value
  holding `=` or `&` was never cut short by Krate, in pages, routes, middleware or actions.

- A server component that calls a function exported by a `"use client"` module (`parseTheme(cookie)` from a
  module that also exports a component) now fails clearly instead of running the island renderer on the
  arguments. The build reports `[KR7118]` at the call, naming the import and suggesting a module without
  `"use client"` that both sides import; a call the build cannot see (a namespace import, a callback) throws
  `Attempted to call parseTheme() from the server but parseTheme is on the client` when the page renders, at the call
  and not as a rejected promise that nobody awaits, so it ends that one request with a 500. Exports that are not
  functions (constants, plain objects) still read normally on the server, which is more permissive than Next.js.
  See docs features/server-components.

- The SSR renderer no longer exits when a render leaves an error behind outside its own promise chain. A server
  component that started a promise nobody awaited and that rejected, or threw from a timer or callback, ended the
  renderer process (Node's default for an unhandled rejection), and every page then answered 503 until the
  supervisor restarted it ("SSR renderer exited unexpectedly"). An unhandled rejection is now logged with the
  request it came from and the renderer keeps serving; an uncaught exception raised inside a request is logged the
  same way, and one outside any request still exits. `krate dev` and `krate start` use the same renderer.

- `useId()` is unique across the islands of a page. Each `"use client"` island and external island numbered
  its ids from the start (`P0-0`, `P0-1`, ...), so two islands repeated each other's ids: Radix's
  `radix-${useId()}` collided between a menu and a command palette, cmdk's `getElementById` focused the wrong
  element, and `aria-labelledby`/`aria-controls` pointed at the wrong ones. An island's marker now carries an id
  prefix (a hash of its module and export, and its place among that component's islands in the document); the
  server render, hydration, content portaled or mounted after hydration, and a router refresh all number from
  it, and a router swap keeps the prefix of the islands it keeps. Ids stay stable per render.

- `krate dev`: an edited "use client" component renders its new code on the server. The renderer re-imported a
  page bundle with a new query after each rebuild, but the render modules of the client components it imports
  (`server-bundles/client/*.ssr.mjs` and their chunks) stayed cached under their old URLs, so SSR kept serving the
  first version of a client component until a restart, and a module first loaded after a rebuild came from a
  newer build than the layout's provider module. The two copies of a context-owning module could then meet in one
  render (a hook failing with its own "needs the layout" guard after several reloads). Imports inside
  `server-bundles` now take the query of the module that imports them, so each reload loads one consistent
  graph (Node only).

- `krate dev`: a route whose client chunk failed to build (KR8009) is served again once the import is fixed.
  A full rebuild during the failure left the page out of the server manifest, and the later single-page
  rebuild only updated entries that already existed, so the route kept its static shell with an empty body
  (`Refreshed 4 server bundle(s)` and nothing else) until a restart. A page missing from the manifest, or one
  that changed between static and request-time rendering, now rebuilds the whole site.

- `krate dev` no longer shuts down when the first build fails. The watcher repeated the full build when the
  dependency graph was empty (a build where no page compiled leaves it so) and returned that error, which ended
  the whole dev process; an `await` in a non-async function was enough. The error now shows on the page and in
  the overlay, the rest of the site keeps serving, and the next save rebuilds.

- `krate dev`: a page added while the server runs is served without a restart. The Node renderer read its
  server manifest once at startup, so a new request-time page (such as `admin/staff/[id].tsx` next to
  `staff.tsx`) answered 500 with `no such page`; the renderer now re-reads the manifest on every rebuild. A
  renderer that was not running at startup (the first build failed, or no page was request-time yet) starts
  when a rebuild brings the first request-time page, and a page that changes between static and request-time
  rendering rebuilds the whole site instead of leaving the server manifest behind.

- `krate dev`: after an edit, a layout's client provider and the client components rendered inside it no longer
  end up with different contexts. A rebuild built the render modules of the rebuilt pages' client components
  one by one, each with its own copy of the provider module, while a full build shares it through chunks, and
  the renderer's registry of client components held the copy of whichever page bundle loaded last. A shell
  component inside a provider (`<Provider><Shell>{children}</Shell></Provider>`) then failed with the app's own
  "needs the provider" guard (500) on every page, until a restart (kratejs/krate#81). A rebuild now builds the
  render modules of every client component together, as a full build does, and a render module finds its
  siblings among those of its own generation.

- `krate dev`: after a rebuild of the whole site (a page added, removed or renamed, or a page changing between
  static and request-time rendering) the island pages loaded with a missing Preact. The shared Preact chunks
  (`/chunks/preact-*.js`, the targets of the import map) were remembered from the first build and not written
  again into the emptied output directory, so every island failed to load until a restart.

- `krate dev`: requests that arrive while a rebuild runs wait for it instead of failing. A rebuild of the whole
  site emptied the output directory first, so pages, scripts and styles answered 404 until it finished, and a
  rebuild of some pages rewrote the server bundles under a request. A page served just before a rebuild, or
  still open in a browser, also named island chunks the rebuild had deleted, which failed with `Failed to fetch
  dynamically imported module`. Requests for pages and assets now wait for the running rebuild (up to a minute),
  and the chunks a rebuild replaced stay served from `.krate/dev-retired-chunks` for 30 minutes. A rebuild
  in turn waits (up to 5 seconds) for the requests already being served, since one that started just before
  it could still answer a 404 or, for a server-rendered page importing its chunks, a 500.

- Types: apps that keep `@types/react` (migrated Next.js apps) failed to type-check because Krate's
  `JSX.Element` is a DOM `Node`, which React's `ReactNode` rejects: `<Link>`/`<Head>` gave TS2786 under
  `jsx: "react-jsx"`, and every element gave TS2322 against React-typed props under `jsx: "preserve"` with
  `jsxImportSource: "@krate/runtime"` (468 errors in one app). New opt-in `@krate/runtime/react-types`
  makes `JSX.Element` also a `React.ReactElement`, fixing both modes; plain Krate apps are unaffected.
  `krate migrate nextjs` writes `src/krate-react.d.ts` importing it when `@types/react` is a dependency.
  See the TypeScript Setup guide.
- Built-in Tailwind: an arbitrary colour with an arbitrary opacity (`bg-[#d81f26]/[.16]`, `/[16%]`,
  `/(--my-alpha)`) emitted `background-color: #d81f26]/[.16`, and the unbalanced `]` made browsers drop
  every later rule in `@layer utilities`. The bracket check now requires the first `[` to close at the
  end of the value, so the `/[...]` modifier is split off like `/15`. In the same families, `/(--alpha)`
  after a bracketed colour containing parentheses (`border-[rgb(1_2_3)]/(--a)`) now resolves,
  `[color:var(--x)]` no longer leaks its `color:` hint into `fill-`, `placeholder-` or a modified `bg-`,
  and underscores in a modified arbitrary colour become spaces. As a last gate, a generated rule with
  unbalanced brackets, a stray `;` or `}` or an unterminated string is dropped, with a build warning
  that names the class, instead of reaching the stylesheet.

- KR7122 "No matching export ... for import `useId`": the React compat module (`@krate/runtime/react`,
  which build-time metadata evaluation bundles in place of React) now exports `useId`, so a layout whose
  `metadata` depends on a module that imports `useId` evaluates and keeps its title and robots tags. A test
  keeps every hook the React compatibility guide lists exported from it.

- A server action called from a client island that answers with `redirect("/path?x=1")` is followed: the
  island's redirect safety check used a mangled character class and rejected any path containing digits,
  upper case letters, `?`, `=` and similar, so only plain lowercase paths worked.

- The SPA router no longer turns an island's `<form action={fn}>` (no `method`) into a GET navigation when
  its submit listener runs before the island's: forms that carry a client action (`__krateForm`,
  `__krateFormAction`, `data-krate-action`) are left to it. The island's own listener already bailed on a
  prevented event, so the action never ran and the answers ended up in the URL.

- A server action passed as a prop to a `"use client"` component (and one imported straight into a client
  module) now posts a `FormData` argument as multipart, like the runtime's own proxy, so
  `useActionState(actionFromProps)` with `<form action={run}>` receives the form instead of `{}`
  (`e.get is not a function`). The revived prop also supports
  `.bind()`. Arguments pre-filled with `.bind()` on the server survive the trip to the island sealed
  (AES-256-GCM, bound to the action id, like inline action captures) in the action URL: the browser never
  sees or sends them, and the action endpoint rejects a forged token or one for another action. The
  action manifest now carries the sealing key for any app with server actions.

- `headers()` in a page now includes `host` (the request's Host, as route handlers already saw it), in
  `krate serve` and in the Node/edge server handler. `x-forwarded-host` is still only what the client or
  proxy sent. The middleware docs now describe the request-header override protocol: the override list is
  the complete set the page sees, it applies to API routes too, and it replaces client-sent values.

- `krate dev` / `krate serve`: a client leaving an open streamed response (an SSE route behind the API
  sidecar) no longer logs an ERROR "panic recovered" with a full stack and a superfluous WriteHeader.
  `http.ErrAbortHandler`, which `httputil.ReverseProxy` panics with on purpose, is passed on to net/http.

- Tailwind: the preflight reset is emitted when Tailwind is on even if no utility class is found. A
  project whose scan dirs held no class names (and whose CSS defined no `@theme` variables) silently lost
  the whole Tailwind stylesheet, reset included. KR7140 is now reported once with its location; the
  import was also reported a second time from `globals.css:0:0`.

- Island entries are named by their content (`chunks/island_<id>.<hash>.js`) and cached as immutable. They
  were named from their source, so an entry kept its name while its code, or the content-hashed chunks it
  imports, changed between builds, and was served `no-cache`. A cache that held it anyway (a CDN's browser
  TTL) paired the old entry with the new build's other islands, and a module they share, such as a React
  context, existed twice on the page (Genesis after a deploy: "`Tooltip` must be used within
  `TooltipProvider`"). The page scripts and server bundles that name an entry are renamed or rewritten with
  it. Each page also carries its build id (`<meta name="krate-build">`), and the SPA router loads a page of
  another build with a full navigation, as Next.js does, instead of running two builds' modules together.
  The renaming reads each output once, names files in dependency order and writes each changed file once
  (`build:content-names` in `krate build --profile`): about 0.2 s on an app with 520 islands, where the first
  version, which rescanned every output for every name, added a minute to each build.
- Preact islands and client components: a component's passive effects (`useEffect`) no longer run before
  its insertion and layout effects when a portal re-renders later in the same render. Krate's effect-order
  shims took the portal's commit (compat's `createPortal` commits while its parent is still rendering) for
  the end of the render. motion's `useEffect` then animated from props its `useInsertionEffect` had not
  handed over yet, so on the Genesis sidebar the labels stayed hidden after the sidebar expanded or a rail
  link was clicked while a Radix tooltip was open or closing.
- `@krate/three`: a resized canvas never shows a blank frame. The container's size reached the renderer
  from the ResizeObserver callback, after the frame's render and before its paint, and `gl.setSize`
  cleared the drawing buffer, so a divider drag flickered. Sizes now arrive in a task of their own, as with
  @react-three/fiber (whose size goes through React state), and a `frameloop="never"` canvas redraws its
  current state at the new size at once.
- `krate migrate nextjs` writes `viewTransitions: "off"` unless `next.config` sets
  `experimental.viewTransition`: Next.js navigates without a View Transition, and inside one Chromium showed
  a `backdrop-filter` surface (the Genesis glass sidebar) darker for a frame. Add the key to a config
  migrated earlier.
- `useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot)` in a Preact island or client component
  hydrates with `getServerSnapshot`, then re-renders before paint the components whose `getSnapshot()`
  differs, as React does. It used to hydrate with `getSnapshot` over HTML rendered from
  `getServerSnapshot`, and Preact keeps the server's attributes and structure while hydrating, so a
  saved value (the Genesis builder's 2D/3D/split layout in `localStorage`) left a wrong switch and a
  broken work area until the next store change.
- A `"use client"` component compiled to Krate's runtime (on a synchronous page) can call
  `useSyncExternalStore` or `useMemo` inline in JSX, `<span>{useSyncExternalStore(...)}</span>`: the call
  lowers like a declared one. It rendered nothing on the server and threw "insertBefore ... is not of
  type 'Node'" in the browser. A named `getServerSnapshot` is now what the build renders, as React's
  server render does; it used to render `getSnapshot` (an inline arrow) or nothing.
- `await import()` of a CommonJS package in client code now resolves to the package's named exports, as
  it does on Next and in an unsplit build. Island chunks are code-split, so the package became a chunk
  whose only export was `default` (`module.exports`), and `const { readPsd } = await import("ag-psd")`
  threw "readPsd is not a function" ("y is not a function" once minified). The same applies to the
  combined server-render build of client components.
- Benchmark harness: the Go API route and SvelteKit targets were silently skipped (stale import,
  peer-dependency conflict), the load generator capped results near 21k req/s, timed builds were not
  cold, a stale Krate CLI could be measured, and the Krate fixtures built against the npm runtime
  instead of the checkout's.
- A client navigation under a kept wrapper island no longer leaves the old page on screen. A "use
  client" provider in a layout (same props on every page, so a navigation keeps it mounted) whose
  children are a page with other islands got the new page appended after its range while the old
  one stayed, with its islands unmounted but their markup left (links, back/forward, `router.refresh()`
  and the refresh after a revalidating action; 0.5.0-rc.8). An outer island's slot listed the nodes of
  the islands nested in it, which went stale when a nested island rendered new children: Preact 10.24
  places a slot's children again on every render and put the old nodes back, and a teardown through
  the slot missed the nested island's current islands. A slot now re-reads its nested islands' nodes
  from the document on every render (keyed by node, and rendered even when Preact would reuse it),
  sets its context scope on its own nodes only, the router syncs kept islands after a swap, and an
  unmount walks each island's current range.
- `import.meta.url`, `import.meta.dirname`, `import.meta.filename`, `__dirname` and `__filename` in server
  code now name the module's own source file instead of the output bundle. A workspace package that did
  `path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..")` or
  `new URL("../../../.env", import.meta.url)` found `<project>/dist/.krate` when bundled into an API
  route, so the files next to its source were not found. Paths are relative to the
  `outputFileTracingRoot` (else the project) and resolved at run time from the bundle's own location,
  so a moved build tree or deploy output keeps working; each CommonJS module reports its own directory
  (the node deploy bundle's global `__dirname` define is gone). `krate deploy --target node` copies the
  files that literal `new URL(..., import.meta.url)` and `path.join(__dirname, "...")` arguments name.
  Next.js with Turbopack gives `import.meta.url` the same root-relative form; Krate also fills in
  `dirname`, `filename` and a real `__dirname`, which Next leaves undefined or fake. Code that relied on
  `import.meta.url` naming the bundle (resolving `outputFileTracingIncludes` files next to it) must now
  resolve from its source file.
- On Windows, `krate build` of a page with several islands could fail with `KR8009 ... Cannot read
  file ".../.krate/context-keys.<hash>.mjs": The process cannot access the file because it is being
  used by another process`. Concurrent island builds could both write that shared module, and the
  second write's rename failed while esbuild had the file open. It is now written once.
- A client navigation keeps mounted islands mounted, as Next.js keeps mounted client components. The
  refresh after a server action that revalidated (also a `revalidatePath` of another page, which
  refreshes the current route as in Next.js 16), `router.refresh()`, a same-page `router.replace` and a
  navigation swapped in the new server HTML including the islands' markup and hydrated the islands
  again without unmounting the old roots: island state was lost, a focused input lost focus, and a
  Radix dialog opened by the island stayed in `<body>` driven by the old root (it never closed, the
  toast after the action never showed). Since the page router also runs on island-only pages
  (d88f756b) this hit every revalidating action there. The swap now keeps an island that is in the new
  HTML too (same component, in document order; on another pathname only with unchanged props): its
  nodes, state and focus stay, it re-renders in place with new server props, its server children
  follow the new HTML in place, and its router hooks follow the new URL. An island the swap removes is
  unmounted first, so its effects and portals are cleaned up. The swap code ships in the island loader
  chunk, so pages without islands do not load it; island chunks' `mount` returns a handle (`update`,
  `unmount`), and an action passed to a client component as a prop announces a revalidation too.
- A `"use client"` component in a server component tree renders no element of its own. The server used
  to wrap it in `<krate-island style="display:contents">` (with a props `<script>` before it), so the
  parent's child combinators and sibling selectors saw the wrapper instead of the component's root:
  under `<div className="space-y-6">` the first card got no margin. Now the island is the nodes between
  `<!--krate-island:{...}-->` (module, export and props) and `<!--/krate-island-->`, and its chunk
  hydrates exactly those nodes in place, for element, fragment, text and empty roots, nested islands
  included. `window.__krateIslands` lists the islands with their status, in place of the
  `data-krate-island-hydrated`/`-error` attributes of the element. Real-React islands keep a
  `<krate-island>` element, which `react-dom` needs as its root container, and so do the external
  React islands of compiled (non-async) pages (`<div data-krate-island>`).
- `useRouter().push/replace` in a client component (island) is a client navigation on a page that has
  islands only. Such a page has no page script, which was the only place the SPA router started, so
  the island's navigation loaded a whole new document (focus and page state lost) and `<Link>`s on the
  page were not intercepted. The runtime chunk now starts the router once the document has run (once:
  a page script that already started it wins), and an island's router copy starts the page's router
  itself if it finds it stopped, or hands the navigation to the page's `navigate`, before it falls
  back to a full load. A site whose pages are all island-only ships no runtime chunk and still
  navigates with full loads.
- `KrateConfig` (@krate/core) types every key the config loader accepts. `deploy.target` takes
  `"node"` and `"docker"`, so the config `krate migrate nextjs` writes for `output: 'standalone'`
  typechecks; `ssr` gains `nodeWorkers`, `apiWorkers`, `apiIsolation` and `rendererWorkers`; the
  top level gains `cache`, `react`, `serverExternalPackages`, `outputFileTracingIncludes`,
  `outputFileTracingRoot`, `envDir` and `envPrefix`; `fonts.preloadLimit`, `i18n.localeLabels`,
  `versions.labels` and the native `fileAssociations`, `workers`, `extensions` and `automation` are
  typed too. A Go test now fails when a config key is missing from the types, and another typechecks
  the krate.config.ts the migrator writes. The migrator also keeps a `NextConfig` annotation in code
  it carries over typed, as `KrateConfig`, instead of leaving the name undefined.
- Server bundles that Node loads as ES modules (instrumentation, Node API routes, server actions, page
  server bundles, Node middleware and the node deploy bundle) import an external CommonJS package through
  its default export, so a named import works even when Node cannot detect the package's exports.
  `import { loadEnvConfig } from '@next/env'` (an ncc bundle) in `instrumentation-node.ts` failed with
  `Named export 'loadEnvConfig' not found` when the sidecar loaded the instrumentation module, and the
  sidecar restarted in a loop. The package is still loaded from `node_modules`; ES module packages and
  dynamic imports are unchanged.
- Failed instrumentation no longer takes a site down silently. The Node API sidecar restarted in a
  loop when `register()` threw or the instrumentation module failed to load, and because requests wait
  up to 30 seconds for the sidecar, every page behind middleware hung for 30 seconds and got `503`.
  Now `krate start`/`krate serve` treat it as a startup failure: no restart, an error that names the
  file and the cause with a hint, exit status 1, and `503` at once for requests made meanwhile
  (`/readyz` answers `503 sidecar-failed`). `krate dev` stays up, shows the error in the log and the
  overlay, answers `503` with the cause at once, and starts the sidecar again when the instrumentation
  file is rebuilt. The node deploy bundle also reports a module that fails to load with Next's message
  before it exits. A sidecar that exits before it listens for any other reason is still restarted,
  but requests stop waiting for it as soon as it exits. Next.js 16 keeps serving `500` for every
  request instead; see docs/guides/self-hosting#instrumentation.
- `krate serve`, `krate start` and `krate dev` send the same `Content-Type` on every OS for common web
  files. On Windows the registry served `.js` without a charset and `.woff2` as `text/plain`; on Linux
  `.otf` was an OpenDocument type, `.ico` was `image/vnd.microsoft.icon` and `.webm` was `audio/webm`.
  They are now `text/javascript; charset=utf-8`, `font/woff2`, `font/otf`, `image/x-icon` and `video/webm`,
  and `.map`, `.cjs` and `.webmanifest` get a type instead of a sniffed one.
- `krate serve`, `krate start` and `krate dev`: a request that reaches the Node API sidecar while it is
  still starting (the first start or a supervisor restart; slower now that `register()` of an
  instrumentation file runs before it listens) waits for it, up to 30 seconds, instead of answering `502`.
  After that bound it answers `503` with `Retry-After` and logs once. Static files, embedded and Go routes
  never wait, and middleware that runs on Node waits the same way.
- The SSR server handler (`krate deploy --target node`, serverless targets) answers a `rewrites` entry whose
  destination is an `/api` route from the API handler, as `krate serve` does. It handed the request to the
  page handler, so `/discord-embed.json` rewritten to `/api/discord-embed.json` returned 404.
- `krate deploy --target node`: a bundled CommonJS dependency that reads `__dirname` or `__filename` (the ncc build
  of `@next/env`, `ioredis`) threw `ReferenceError: __dirname is not defined` when the server loaded it, which for
  `@next/env` failed `instrumentation.ts` at start. Both now name the server bundle.
- `@krate/auth`: `defineAuth` accepts an Auth.js adapter (`@auth/drizzle-adapter` and the other `@auth/*-adapter`
  packages) in its types: they mark `createUser`, `getUser` and the other user and account methods optional,
  which failed to typecheck against the stricter `Adapter`.
- `krate migrate nextjs`: the generated `NextResponse` and middleware shims typecheck under
  `noUncheckedIndexedAccess` and the response carries a typed `cookies` (`res.cookies.set(...)` was an error on `Response`).
- `krate deploy --target node` in a pnpm workspace: a page, action or middleware bundle that reaches a
  dependency installed only under a workspace package (`packages/db/node_modules`) imports it by file
  URL, which the server bundling step could not resolve ("Could not resolve file:///...node_modules/.pnpm/...").
  The URL is now bundled, or kept as the bare package name when the package is external (native), and
  the node output copies that package from where the URL found it instead of warning that it is not installed.
- Redirect and rewrite destinations: an optional parameter (`:rest*`, `:rest?`) that matched nothing now
  takes its preceding `/` with it, as in Next (`/n/:a/:b*` to `/t/:a/:b*` sends `/n/x` to `/t/x`, not
  `/t/x/`), in `krate serve` and in the SSR server handler.
- `krate migrate nextjs`: a project file that stays in place but imports a file the migration moves
  aside (a test importing `./proxy`, a helper importing a route file) now has the import repointed at
  the new location (`proxy.ts` becomes `middleware.ts`, which also exports `proxy`); an import with no
  replacement is reported as a manual item naming the importer.
- `krate migrate nextjs`: `@krate/three` and `@krate/konva` were written with the runtime's version range
  although they version independently, and a `transpilePackages` entry for a workspace package that
  exposes only subpaths (`"exports": {"./*": "./src/*.ts"}`) was reported as unresolved.

- KR7116 (two modules export the same name) no longer fires for one package reached from two checkouts,
  such as a project copy whose `node_modules` links lead back into the original: two files with the same
  name and identical source count as one. The warning names the files by project-relative path
  (`packages/a/settings.ts and packages/b/settings.ts`), not by base name, and `KRATE_DEBUG=exportclash`
  prints the full paths of the modules involved. Two more false positives are gone: a module that
  re-exports an imported binding (`import { X } from "./m"; export { X }`) does not own `X`, and a
  server page's client components are bundled apart from each other, so the same export name in two of
  them cannot clash (the warning is held until the build knows the page has a shared namespace, like KR8310).
- KR8310 words its hint for the cause: a prefixed variable that is not set says which `.env` files and
  directory Krate reads, a twin under another public prefix (`NEXT_PUBLIC_X` set while the code reads
  `KRATE_PUBLIC_X`) is named, and a prefix that is not in `envPrefix` says to add it.
- An arbitrary variant with a selector list scopes every selector to the class, as Tailwind v4 does:
  `[&>a,b]:` is `.x > a, .x b` (a part without `&` is a descendant). The bare `b` matched every such
  element on every page, e.g. shadcn's field `[&>[role=checkbox],[role=radio]]:mt-px` moved every radio.
- The production runtime chunk is bundled per site from the runtime's ES modules: only the exports the
  site's code reaches ship and are defined on `window` (the router API always is), and the pieces share
  one copy of esbuild's module helpers. A counter page's runtime drops from 29.3 kB to 19.3 kB gzip (10 kB
  with `spa: false`), the docs site's from 31.6 kB to 26.2 kB. Code that reads
  `window[name]` gets the full runtime; older `@krate/runtime` packages keep the prebuilt pieces.
  Same-origin scripts from `public/` that pages load count as client code, and
  `clientRuntime: { exports: "all" }` ships every export for code the build cannot see.
- Imported client components (layouts, the docs theme, library components) hydrate from shared,
  content-hashed chunks under `chunks/c/` instead of being compiled into every page script; a page
  script keeps one call per instance with its ids and data. Docs page scripts drop from 3.5-7.4 kB to
  0.5-1.6 kB gzip and a 4-page client-side visit loads 3.8 kB of JS after the first page instead of 14.7 kB.
  `sharedChunks: false` restores per-page code.
- The Pagefind step no longer skips itself on a fresh or wiped `dist` just because the docs content is
  unchanged: it also needs the index in the output directory, and indexer option changes re-run it.
- The CSS minifier drops the remaining optional spaces: between rules and before `{`, around the `>` `+` `~`
  combinators and after commas in selectors, in `@media`/`@supports`/`@container`/`@layer` preludes and in
  values, before `!important`, and the leading zero of `0.5` and `-0.5`. Custom property values, strings,
  `url()`, `calc()` operators and `:nth-child()` arguments are untouched. About 1.2% smaller gzipped CSS.
- `<Image>` variants are smaller: PNG variants use best compression, stay 8-bit paletted when the source is
  indexed or uses at most 256 colours, and a PNG source smaller than its re-encode is copied as is (the
  examples' 7.1 kB `hero.png` no longer becomes a 32.4 kB 1600w variant). The blur placeholder is PNG or JPEG,
  whichever is smaller, and the default `sizes` for an `<Image width={W}>` is `(max-width: Wpx) 100vw, Wpx`.
- Code blocks ship less markup: the copy button renders both icons and switches them with a `data-copied`
  attribute (no per-block checkmark `<template>`), and highlighted code drops chroma's per-line wrapper spans
  unless a line is marked with `highlight`. `docs/reference/config` goes from 4,161 to 3,639 DOM elements;
  colours and the copied text are unchanged.
- Islands load without a waterfall: the islands a page mounts on load share one entry chunk, and the page
  `modulepreload`s it with every module it imports (the Preact chunks through the import map), never what
  only a `client:visible`/`client:idle` island or a lazy `import()` loads. `/react-demo` drops from 78 to 14
  requests and 162 to 114 kB of script; its last island mounts at 2.5 s instead of 9.0 s (Fast 3G, 4x CPU).
- Page CSS is split by source: a theme, each component stylesheet and the page's own CSS are separate
  hashed files that every page using them shares, linked in the same order, so the cascade is unchanged.
  A visit across four docs pages downloads 17.7 kB of CSS instead of 35.4 kB (`krate dev` keeps one sheet).
- Component CSS ships only for the components a page uses: the bundler honours `"sideEffects"` in a
  package's `package.json`, so importing one component from a barrel no longer pulls in every component's
  stylesheet. `@krate/components` declares `["*.css"]`; the markdown guide's CSS drops from 17.9 to 11.9 kB gzip.
- Smaller per-page hydration code: a handler named by its declaration (`onClick={handleCopy}`) is bound by
  name instead of repeating its body, and empty props registrations, unused helpers and folded locals, and
  empty component scopes are left out. Docs-site page scripts drop from 709 kB to 661 kB gzip in total.
- A client component's hydration props carry only what its client code reads. Props used only to render
  the HTML (a docs sidebar tree, breadcrumbs, page metadata) are no longer copied into every page script: docs-site
  page scripts drop from 962 kB to 709 kB gzip in total, and editing one page's sidebar entry no longer
  changes the script hash of every other page.
- Production runtime trimming reads client code as code: names in strings, comments and text no longer
  pull in optional runtime pieces, and `"use server"` in a code sample no longer marks a page as having
  server actions (which shipped every piece). The docs site ships only the list piece (runtime chunk
  46.6 kB to 31.4 kB gzip), and a heading no longer changes the runtime hash of the whole site.
- The build's size table counts the chunks a page's scripts import (island chunks, shared modules,
  import-mapped packages) in its JS column, so a React-heavy page no longer reports less than half of
  what it loads. A footnote notes routes that load mermaid or KaTeX from the CDN, which are not counted.
- Output audit and per-route size budgets run in `go test ./...` (`TestOutputAudit`, `TestOutputBudgets`);
  the budgets snapshot is `internal/build/testdata/output_budgets.json`.
- `Select` and `Command` generate their ids at render (through `useId`), so the server HTML has unique ids
  and a real `aria-controls` instead of an empty prefix (`-list`, `-opt-0` on every instance) until mount.
- The docs search box sets `aria-controls` only while its result list is in the DOM. It named an id that
  existed only inside a `<template>`, so the reference was dangling in the server HTML.
- The sitemap's `lastmod` for generated docs pages is the markdown source's date (frontmatter `lastUpdated`,
  else its git history), the date JSON-LD already used. It read the git history of the generated file, so
  most docs URLs carried the build date.
- Heading ids follow GitHub's slug rules: a heading such as "Go (components & API routes)" is
  `#go-components--api-routes` (runs of spaces and hyphens are no longer collapsed), so links written the
  GitHub way work. Four docs links to the old collapsed form were updated.
- Heading anchors in docs follow the heading text, are named "Link to section: <heading>" and hide the `#`
  glyph from assistive technology. The heading carries its text as `aria-label`, so its accessible name is
  the text alone (the link used to be read as part of every heading). Class, position and hash are unchanged.
- The generated CSP `<meta>` is the first element after `<meta charset>` (it was last in `<head>`, after the
  inline scripts it covers) and hashes the exact bytes of each inline script, style and `style` attribute, as
  browsers do. Pages with the mermaid or KaTeX loaders also allow `https://cdn.jsdelivr.net`.
- Pages without a `<title>` get one from `site.name` (the fallback `og:title` already used), instead of
  none, or a generic "Krate App" when the page had no head tags at all.
- Head de-duplication keeps the light and the dark `theme-color` (keyed by `name` and `media`) and every
  `<link rel="icon">` or `apple-touch-icon` variant with a different `sizes`, `type` or `media`. A page-level
  tag still replaces a layout tag with the same key.
- The generated compatibility and diagnostics pages escape `<`, `>` and `&` outside code spans, so text like
  `<Suspense>` and `this.<name>` is no longer parsed as an HTML element and dropped from the page.
- Production builds write `.br` and `.gz` siblings by default (`compress` was opt-in), so `krate serve` and
  static hosts send brotli with no config; set `compress: { brotli: false }` or `{ gzip: false }` to turn one
  off. Brotli runs at level 10 for HTML and other text (was 6; 8% smaller) and 11 for scripts and CSS.
  `krate dev` is unchanged.
- `krate deploy` adds `Cache-Control: public, max-age=31536000, immutable` for the build's content-hashed
  assets to `_headers` (Netlify, Cloudflare) and `vercel.json`/Build Output routes. The list comes from the
  build manifest, the same one `krate serve` uses; your own `headers` rules win, and HTML is never immutable.
- Font preloads are chosen per page: sans faces always, monospace faces only on pages whose HTML has `<pre>`
  or `<code>` (the docs site no longer preloads JetBrains Mono, 40 kB, on pages without code). A preload whose
  file the site does not serve is skipped with a warning. `@krate/base-docs-theme` now ships Inter and
  JetBrains Mono (bundled and hashed), so apps using it no longer preload two 404s. Files that a layout's
  stylesheet references by relative `url()` are now copied to `dist/assets/`.
- The docs search module is minified and content-hashed (`search.<hash>.js`, 13 kB to about 6 kB) and is
  loaded when the search box is first used instead of on every page. `search.load: "eager"` keeps the
  old deferred script. The build warns (KR7147) when a page links a `.css` file from `public/`, which
  is neither minified nor hashed; the docs site's own `site.css` now goes through the CSS pipeline.
- Docs search no longer throws on sites without i18n (the emitted `LOCALES` was `null`, not `[]`).
- Markdown pages import `Code` and `Aside` from `@krate/components/code` and `/aside` instead of the
  package root, so they no longer ship the CSS of every component in the library (about 52 kB raw,
  7.6 kB gzip per docs page).
- `Link` prefetches on hover, focus and touch only; it no longer prefetches every link that scrolls
  into view (about 40 requests and 200 kB gzip per docs page). `prefetch="viewport"` (or the new
  `prefetch: "viewport"` config option) opts back in, capped at 5 links per page, and no automatic
  prefetching happens under Save-Data or a 2g connection.
- `markdown.mermaid` and `markdown.math` no longer load their CDN assets on every page. A small loader
  imports mermaid (now pinned to 11.17.2, was the floating `@11`) or KaTeX (0.16.11) only when the page has a
  diagram or math, including after client navigation; pages without them make no CDN request, and a site
  with none emits no loader. On the docs site that is about 200 kB gzip and 19 requests per page.
- Tailwind output matches Tailwind v4.3 in the places it still differed. `shadow-*/N`,
  `inset-shadow-*/N`, `text-shadow-*/N` and `drop-shadow-*/N` set the default shadow colour's alpha to
  N% (they multiplied it, so `shadow-lg/20` was ten times too faint), and accept arbitrary shadows and
  `/(--alpha)`. Default breakpoints, `container` widths and `max-w-screen-*` are `40rem` to `96rem` instead
  of px, so they follow the browser's font size. Gradient stops, positions and shadow alphas are registered
  with typed `@property` syntaxes, so `transition-colors` animates gradient changes. The sheet gains
  Tailwind's `@layer properties` reset for browsers without `@property`; `bg-linear-*` and the preflight
  placeholder colour keep a plain fallback; `hyphens-*` adds `-webkit-hyphens`; `rounded-full` is
  `calc(infinity * 1px)`; and `data-[...]`/`aria-[...]` values that would make an invalid selector
  (`data-[foo_bar]`, `aria-[.x]`) produce no rule. A golden test now compares built-in utilities and
  variants with real Tailwind output.
- Tailwind arbitrary values follow Tailwind v4's type inference and are accepted where Tailwind accepts
  them. `rounded-[calc(var(--radius-md)-2px)]` and other unhandled `prefix-[...]` values are normalized
  (they kept `-` unspaced inside `calc()`, an invalid declaration); `blur-[calc(...)]` and
  `backdrop-blur-[...]` wrap the value in `blur()`; `bg-[14px]`, `bg-[50%]` and `bg-[calc(...)]` set
  `background-position` (not `background-size`; use `bg-[length:...]`), `text-[red]` and other values
  that are not sizes set `color`, `font-[calc(...)]` sets the weight, unitless `ring-[2]` and
  `from-[0]` are colors, and unknown values on borders, outline, rings, divide and scrollbar are colors.
  `filter-[...]`, `backdrop-filter-[...]`, `flex-grow-[...]`, `flex-shrink-[...]`, `font-features-[...]`,
  `mask-radial-at-[...]`, `@container-[...]`, `divide-x-[...]` and negative `-col-[...]`, `-row-[...]`,
  `-mask-linear-[...]` and `-mask-conic-[...]` are new.
- `@apply` with a variant (`md:flex`) in a rule whose last declaration has no semicolon no longer glues
  the generated nested rule onto that declaration.
- Releases publish every package that is not private, at one version. `@krate/app` was never versioned or
  published, so `npm install` in a `krate native init` project failed with E404; it is published now, and the
  template pins `@krate/app`, `@krate/core` and `@krate/runtime` to the release version instead of
  `^0.1.0`/`^0.5.0`. `@krate/three` and `@krate/konva` kept a `^0.1.0` peer range on `@krate/runtime`, so npm
  refused to install them next to the matching runtime (ERESOLVE); every `@krate` peer range now follows the
  release. `@krate/runtime` no longer ships its compiled tests, and the release notes name `create-krate-app`
  and `create-krate-docs` as published. One list, `scripts/release-packages.mjs`, drives `set-version`,
  `check-version` and the install smoke test, which now installs every package together, checks each
  manifest's files and runs both scaffolders and `krate native init`; `check:release` fails when a package
  is left out of it, the publish step or the release notes.
- `krate build` no longer writes server bundles that point at island chunks it never wrote. Since the
  batched chunk checks, pages that used the same icons from a package such as lucide-react from different
  directories could each record a chunk named after their own directory, while only the first was written:
  the browser got a 404 and the island (an account menu, sidebar tooltips) never mounted. The build now
  also checks every quoted `/chunks/` URL in its HTML, scripts, server bundles and manifests and fails with
  KR7146 when one names a chunk that is missing.
- Merged resource-hint renders run on the Node or Bun build worker again instead of the embedded engine
  (their preamble named QuickJS's `InternalError`, which kept them off the worker): about 4 s off a cold
  build of a 98-route migrated app.
- A component rendered in a scene (or as a list row) that reads a value from an earlier hook result
  (`const store = useStore(); const get = store.getState;`) threw "Cannot access before initialization": the
  compiler re-declared the pure `const` at the top of the body, above the hook it reads. It now stays where it
  was declared.
- Vendored npm code that computes `new URL("./x", import.meta.url)` at module scope (three's `DRACOLoader`)
  threw while the page loaded, because the classic-script bundle left `import.meta` empty. `import.meta.url` is
  now the URL of the running script there, and in the build-time island render.
- `@krate/three`: a scene component called without children received `children: []` instead of no `children`
  prop, so `props.children ? a : b` took the wrong branch (drei's `Lightformer` rendered no material).
- A `"use client"` component of a server-rendered page that calls `useSyncExternalStore(subscribe, getSnapshot,
  getServerSnapshot)` failed the server render when `getSnapshot` reads `window`: preact/compat ignores the third
  argument. Server renders of Preact islands now use `getServerSnapshot`, as React does.
- A `lazy()` (or `use()`) with no `<Suspense>` of its own inside a `"use client"` component threw its promise out
  of the island ("Uncaught Promise") and the component never appeared. The root of a client island is now a
  Suspense boundary, as React's root is: the server HTML stays until the code has loaded.
- `krate migrate nextjs` maps Next.js' default response compression to build-time precompression
  (`compress: { brotli: true, gzip: true }`, left out for `compress: false`). A migrated app was gzipped on the
  fly at Go's default level, about 4% larger than Next.js' gzip on the same JavaScript.
- `krate migrate nextjs` turns `dynamic(() => import(...), { ssr: false, loading })` into a lazy component inside
  `<Suspense fallback={loading}>`, so the loading fallback also shows while the chunk loads, as in Next.js.
- A component migrated to `@krate/three` that a real-React island renders (a react-konva editor that also shows the
  3D preview) runs as `@react-three/fiber` there instead of failing the build with "Decorators are not valid here";
  without fiber installed the build names what to install.
- `import { z } from 'zod'` in an island no longer ships all of zod. zod's index re-exports its API as a namespace
  (`import * as z from "./v4/classic/external.js"; export { z }`), and esbuild builds a namespace that reaches a file
  through another module as an object holding every export, so the island got every schema type and every
  `zod/v4/locales` file (454 kB, 93 kB gzipped, against 113 kB on Next.js). Client builds now import such a namespace
  from its own module when the index only re-exports it, so `z.string()` keeps only what it uses (an island with
  `z.string().min(2).parse()` ships 33 kB gzipped of zod and no locale). A shared island chunk is tree shaken the same
  way: an island imports a shared module through a stub that names its exports, so esbuild turns `z.string()` into a
  named import, and the chunk exports only the names some island reads.
- Modules in an import cycle that both Preact and real-React islands reach are bundled once again, into one shared
  chunk, instead of once per kind of island. Refusing to share them kept two copies, with separate module state, of
  every module whose imports reach a cycle: zod (whose `core.js` and `util.js` import each other) and the app code
  built on it were bundled twice on every page with both kinds of island. Each cycle is now bundled into its own
  chunk that imports the cycle's first module first, the one the islands reach first, so it runs in the islands'
  order; other modules import its members through small re-exporting chunks. `KR8017` no longer reports cycles.
- `krate build` of a large server-component app is about 4.7x faster: a 98-route Next.js 16 app migrated with
  `krate migrate nextjs` (470 islands, three.js, workspace packages) builds in about 96 s instead of 455 s on 12 cores
  (`next build`: 99 s), with the same HTML, chunks and CSS. Every page re-bundled its async layouts and checked each
  "use client" module under one build-wide lock, and the server render modules of client components built one at a
  time; the check builds now run batched with the other pages' while the pages go on, code-split so the dependencies
  the checked modules share are printed once, layouts are prepared once per build, API routes build in parallel beside
  the pages, a shared module is parsed once per build (it was parsed once per worker, and re-hashed on every lookup
  under the cache lock), and quadratic passes over clashing export names and over the exports of shared island modules
  are linear. Build-time JavaScript (metadata, `generateStaticParams`, resource-hint renders, island server renders)
  runs on Node or Bun when one is installed, in a few long-lived workers with a fresh context per evaluation, instead
  of the embedded engine; `KRATE_BUILD_JS=quickjs` keeps the embedded engine. A layout's static `metadata` is
  evaluated once per build, and a page whose own metadata is a literal (also through `const` literals it imports) no
  longer runs its module for it. The server render modules of client components (`.krate/server-bundles/client/`) are
  now one code-split build: modules they share are emitted once in `client/chunks/` and loaded once per server
  process, instead of being copied into every module. An API route is bundled only for the runtime that serves it: the
  embedded runtime's bundle by default, the Node one alone with `ssr.apiRuntime` `node`, `bun` or `deno`. A route that
  provably imports something only Node can load (a Node built-in, a native addon, a `serverExternalPackages` entry,
  also through a package it imports) gets its Node bundle and a small stub for the embedded runtime, without bundling
  its packages for QuickJS first; each package is checked once per build. Rebuild after changing `apiRuntime`;
  `krate serve` warns when the build is for another runtime. `--profile` now breaks the whole build down: build phases
  that add up to the total, each page step summed over pages, work beside the pages and every esbuild call by caller.
- Client components inside server components no longer ship their server children again inside their props. The
  children (and JSX-valued props such as `userMenu={<UserMenu />}`) were rendered into the page and also sent as an HTML
  string in the island's `data-props`, nested once per enclosing client component, so a page under a root
  `<Providers>{children}</Providers>` carried its whole body two or three times (2-7x the HTML of the same page on
  Next.js). The browser now adopts the server-rendered nodes in place, a slot is sent as HTML only when the component
  did not render it on the server (closed dialog content, real-React islands), and props travel in a
  `<script type="application/json">` before each `<krate-island>` instead of an entity-escaped attribute. Each island's
  props are in the document once at any depth; nested islands keep the provider's context, and server children hidden
  and shown again by their client parent keep their nodes and state.
- react-dom resource hints (`preload`, `preinit`, `preconnect`, `prefetchDNS`, `preloadModule`, `preinitModule`) called
  while a client component renders reach the `<head>` of the server HTML, once per URL, for Preact islands on static
  and force-dynamic pages (before, the build-time render dropped them) and for real-React islands and client
  boundaries, which the server does not render: the build renders each once with react-dom/server only to record its
  hints (with the island's build-time props, a boundary without props, npm packages other than React stubbed out;
  errors are ignored). In the browser a hint whose `<link>` is already in the document adds nothing, so a file the
  page also `fetch`es is requested once instead of twice (with Chrome's "preloaded but not used" warning).
  `crossOrigin` is written as React writes it (`crossorigin=""` or `"use-credentials"`). `KRATE_NO_REAL_HINTS=1`
  turns the build-time render off.
- A `ref` on a function component without `forwardRef` reaches its element in Preact islands, as in React 19: the ref
  is passed as an ordinary prop instead of binding to the Preact component instance. Radix `asChild` triggers
  (`TooltipTrigger`, `DropdownMenuTrigger`, `DialogTrigger`, `PopoverTrigger`) around shadcn-style components no longer
  throw `getBoundingClientRect is not a function` or `addEventListener is not a function`, on Preact 10 and 11.
- `krate migrate nextjs` gives `lazy()` the `{ default }` module it needs when a `next/dynamic` loader resolves
  to a named export or straight to a component, which Next allows: `.then((m) => m.Pane)` becomes
  `.then((m) => ({ default: m.Pane }))`, `.then(() => Pane)` becomes `.then(() => ({ default: Pane }))`, and
  other `.then(...)` loaders go through an `asLazyModule` helper added to the file. Before, such loaders failed
  with `Minified React error #306` in real-React islands.
- An unset `process.env.X` in browser code (Preact and real-React islands, client boundaries, lazy chunks, workers and
  library code such as polygon-clipping) reads as `undefined` instead of throwing `ReferenceError: process is not
  defined`; a bare `process.env` and `process.env[name]` work too. Set `KRATE_PUBLIC_*` values and `NODE_ENV` are still
  inlined.
- A module that both Preact islands and real-React islands import, and that does not depend on React (for example a
  cache with `let attempt: Promise<boolean> | null` that dedupes a fetch), is bundled once into a shared `isn_*` chunk that
  both import, instead of once per island bundle, so its module-level state is shared and the fetch runs once. The chunk
  re-exports only what the islands use, so a library both reach stays tree shaken. A duplicated module that keeps state
  because its imports reach React (a zustand `create` store) is reported with `KR8017`, which names the import chain
  (`src/lib/store.ts -> zustand/esm/index.mjs -> "react"`). On a page with client boundaries every module was first
  treated as reaching React, because the Preact bundle injects a file the real-React bundle does not; a module whose
  imports never reach React is now shared there too, and is never reported.
- A shared island chunk no longer evaluates a module in an import cycle before the module it reads at its top level
  (`TypeError: he is not iterable` on every page with islands). Code splitting orders the files of a chunk by their distance
  from an entry, so a chunk shared by Preact and real-React islands could enter a cycle such as
  `fx-kinds -> template -> fx-stack -> fx-kinds` at another module than each island bundle did. Modules in an import cycle
  now stay in each island bundle, as before the shared chunks; `KR8017` names the cycle when such a module keeps state.
  Type-only imports were never part of it: esbuild drops them before it orders modules.
- A dynamic `import()` in a module that runs only in an island no longer also gets a standalone chunk. The island
  bundles already split it into their own chunks, which import the modules the island loaded (one instance of each).
  But the page build wrote a second, self-contained copy with every dependency inlined (1.6 MB for a three.js
  module) that nothing ever requested. A dynamic-import chunk is now written only when the page's own script loads it.
- A module that mentions `Link` (or another compiler-provided tag) only in a comment, a string, an object key, a member
  name or a type is shared between Preact and real-React islands again. Only a free reference to the name, which the
  injected tag would resolve, keeps a module in each bundle.
- A CSS `@import` of a local stylesheet that does not exist (for example `@import './missing.css'`) now fails
  the build with the file, line and column (KR7145) instead of being shipped as written and 404ing in the
  browser. Remote `@import url(https://...)` is unchanged.
- `krate migrate nextjs` reports a manual item for every file elsewhere in the workspace (a sibling
  package's stylesheet or module) that points into the `src/app` tree it moves aside, naming the file, line
  and new path, instead of silently breaking that package.
- `asChild` on a client component now works when its child comes from server JSX, as in Next.js: a shadcn account menu
  (`<DropdownMenuTrigger asChild><Button><Avatar />...</Button></DropdownMenuTrigger>` with a directive-less `Button`) opens on
  click and the button gets `aria-haspopup`, `aria-expanded` and the trigger's handlers. The child travels as an element tree with
  the server component at its top rendered to its element, so Radix's `Slot` can clone it, and a client component inside it (the
  `Avatar`) renders in the same island instead of as a separate island. A child that can only be sent as HTML logs a warning.
- Client components inside the server children of a `"use client"` provider now see its context, as in Next.js: a root layout
  that renders `<Providers>{children}</Providers>` with Radix's `TooltipProvider` no longer makes a page's `Tooltip` throw
  `` `Tooltip` must be used within `TooltipProvider` ``. Nested Preact islands mount under the provider's instances, real-React islands
  get their own copy of each context with the provider's value (and its updates), and the server renders nested components inside
  the context instead of failing the request.
- Passive effects in Preact islands run in React's order: the effects of a commit run before the next render starts, also when a
  layout effect schedules it. Radix `Tooltip` (1.2 and later) in a Preact island no longer closes the moment it opens.
- A real-React client component (one that reaches a reconciler library) that receives server-rendered children no longer fails
  with React error #62: the children's wrapper element now gets its `display: contents` style as an object.
- The HTML minifier keeps white space inside a `<pre>` after a stray end tag the parser ignores (`<p>a<pre>b</p>  `):
  `<pre>` closes the open `<p>`, so the `</p>` closes nothing and the text after it is still preformatted.
- The build plugins that give client code React 19 hooks and value-returning router hooks no longer race when
  esbuild resolves modules in parallel (a data race under `go test -race`).
- `<Link>`, `<Image>` and the other compiler-provided tags no longer throw `ReferenceError: Link is not defined` in real-React
  islands (anything that reaches a reconciler library such as `@react-three/fiber`). The island bundle now gets React versions
  of the tags for the ones a module uses without importing them, as Preact islands already did. `Link` emits the attributes of
  Krate's compiled `<Link>` (base path, `data-krate-link`, `data-prefetch`, `replace`, `scroll`, external links), navigates on the
  client through the router and starts the router on a page whose only client code is islands.
- A server-rendered shadcn `<Button asChild>` no longer emits `<[object Object] ...>`. The server renderer now runs element types
  that are React objects (`forwardRef`, `memo`, `lazy`, context Provider and Consumer) as components, whether they are used directly,
  through a variable tag or as `Slot.Root`, and Radix's `Slot` merges its props onto the child. Any other object or symbol type is a
  render error instead of a bogus tag. `<Link>` on the server now forwards `data-*`, `aria-*`, `style` and other attributes to the
  anchor, and a build-time `Slot` around forwarded children keeps all of its attributes, not only the class.
- Props sent from a server component to a client component can be a `Date`, `Map`, `Set`, `bigint`, `undefined`,
  `NaN`, `Infinity`, `-0`, a typed array, `ArrayBuffer`, `DataView` or a `Symbol.for` symbol, as with React
  Flight. The client component (and its server render) receives the same type, so Drizzle rows no longer fail
  with "is an instance of Date". Class instances and functions are still rejected.
- Client components and islands that call `React.useOptimistic`, `React.useActionState`, `React.use` or
  `useFormStatus` from `react-dom` no longer fail with `useOptimistic is not a function` (HTTP 500 on SSR):
  the `react` that Preact-based code receives now provides the React 19 hooks `preact/compat` lacks, and
  async `startTransition`/`useTransition` keep optimistic updates applied until the action settles.
- `krate migrate nextjs`: `NextResponse` in a migrated middleware is now a `Response` subclass, so
  `new NextResponse(html, { status: 404 })` works, and `NextResponse.next({ request: { headers } })`,
  `next({ headers })` and `rewrite(url)` are mapped instead of dropped. Middleware can continue with changed
  request headers (`x-middleware-override-headers` and `x-middleware-request-<name>`, as in Next.js) in the
  embedded, Node and serverless runtimes, and layouts see them through `headers()`. A middleware rewrite no
  longer triggers the `trailingSlash: "never"` redirect.
- Builds of large apps with many client components are about twice as fast: the client-boundary pass resolved
  the real path of every module once per client module. Real paths are now cached for the duration of a build.
- `krate migrate nextjs`: a route segment named like a Krate special file (`app/auth/error/page.tsx`,
  `loading`, `not-found`, `404`, `500`, `template` and the others) now migrates to `<segment>/index.tsx`
  instead of `error.tsx`, which Krate treated as a segment error boundary and failed the build.
- `krate migrate nextjs`: a `loadEnvConfig(path)` call in `next.config` with a static path (a literal,
  `path.resolve(__dirname, '../..')`, `join(process.cwd(), '..', '..')`, `fileURLToPath(new URL(...))`)
  now writes the matching `envDir`, so a monorepo-root `.env` is read; only a path that cannot be
  resolved statically stays a manual item.

- `usePathname()`, `useSearchParams()`, `useParams()` and `useRouter()` return plain values (a string,
  a `URLSearchParams`, an object, a router) in every React-model client component: a `"use client"`
  module under a server component, an island that uses an npm React package, and real-React islands.
  They returned signal getters there, so `pathname.startsWith(...)` and `searchParams.get(...)` threw
  `is not a function` and the active nav item and filters stayed broken. These components now re-render
  on client navigation.
- Server bundles (`krate start`, SSR and ISR pages) apply the project's tsconfig `paths`, including
  ones inherited through `extends`, so `@/components/x` imports no longer stay as bare package imports
  that fail with `ERR_MODULE_NOT_FOUND` and answer 500.
- A package that only a workspace package depends on (pnpm installs `@aws-sdk/client-s3` under
  `packages/storage/node_modules`) now loads in server bundles, server actions and Node API routes: when
  Node could not find the package from the output directory, the bundle imports the file that was resolved.
  An import that does not resolve at all is reported by the build instead of being left for run time.
- A bundled CommonJS dependency of a client component (such as Next's `next/script`) that calls
  `require("react/jsx-runtime")` no longer crashes server rendering with `Dynamic require of
  "preact/jsx-runtime" is not supported`; React and Preact requires share the one Preact instance.
- A middleware that imports Node built-ins or a database driver no longer makes `krate start` serve with no
  middleware: the build compiles it for the Node sidecar (QuickJS rejected the bundle's `import` lines as
  `SyntaxError: expecting '('`), a middleware that still fails to load stops startup instead of being skipped,
  `krate migrate nextjs` sets `ssr.middlewareRuntime: "node"` for it, and every KR7160 middleware hint names
  that setting.

- A lazy `import()` in a module that only server code reaches (an API route, an async server page, a
  server component) no longer becomes a browser chunk, so a `await import('@/server/queues')` that pulls
  in Node modules no longer stops the build with "dynamic import chunk error".
- KR8013 is no longer reported for a module without a directive that is imported only through
  `"use client"` modules; as in Next.js it is client code. Only a hook call the server tree reaches
  without crossing a client module is an error.
- KR7116 is no longer reported for one file that the build reaches under two paths (a workspace package
  linked through `node_modules` and also read by its real path); it listed every export of such a file
  as clashing with itself, 205 warnings for one migrated monorepo.
- Build-time evaluation of `metadata`, `generateStaticParams` and endpoint modules resolves npm packages with
  the Node conditions, so a package with a `browser` entry that throws without a window (such as
  `node-abort-controller`) no longer fails the layout's metadata with KR7122.
- A build with many pages could hang for good while planning private-name renames: bundles took the read
  locks of the shared module programs in different orders and deadlocked against a queued transform. The
  locks are taken in path order now.
- React 19 `react-dom` resource hints (`preload`, `preinit`, `preconnect`, `prefetchDNS`, `preloadModule`,
  `preinitModule`) work in server bundles and in client components rendered by the server: the tags go into the
  `<head>` of the response once each, and in the browser they are added to the document head if missing. A
  server module that imported `react-dom` used to fail with `ERR_MODULE_NOT_FOUND` and a client component with
  `'preact/compat' does not provide an export named 'preload'`, which made every page that called them return 500.
- A server component can pass JSX in any prop of a client component (`userMenu={<UserMenu />}`, an array of
  elements, a client component inside the slot), not only as `children`. The slot is rendered on the server,
  appears in the server HTML and hydrates with the island.
- An `error.tsx` under an async layout is prerendered without that layout, as every error page is, instead of
  being rendered per request with no `error` prop (`Cannot read properties of undefined (reading 'digest')`). The
  error page also receives `retry` next to `reset`.
- `krate migrate nextjs` converts `next/script`: `afterInteractive` becomes a deferred `<Script>`, `lazyOnload` an
  async one, `beforeInteractive` a `<script>` in `<Head>` (inline children, `id`, `src` and `data-*` kept);
  `strategy="worker"`, a computed strategy and `onLoad`/`onReady`/`onError` handlers become manual items, and Next's
  client `script.js` no longer reaches the bundle.
- `krate migrate nextjs` also rewrites `after` (and `unstable_after`) from `next/server` in page, layout and module
  files, whether imported alone, combined with other `next/server` names or aliased, to `@krate/runtime/server`.
- `krate migrate nextjs` converts `dynamic<Props>(() => import(...), { ssr: false, loading })`, including the type
  argument: the result is a lazy component behind a client-mount gate, so the server markup is the `loading`
  fallback and the browser mounts the component from its own chunk (no more `dynamic is not defined`).
- The middleware matcher that `krate migrate nextjs` generates only rewrites path-to-regexp parameters (`/:name`,
  `(regex)`, `*`, `+`, `?`) and leaves regex groups such as `(?!...)` and `(?:png|jpe?g)` alone, so Next's default
  matcher no longer throws `Invalid regular expression` (every request answered 503).
- `krate migrate nextjs` writes `trailingSlash: "never"` (Next's URL form; `"always"` when `next.config` sets
  `trailingSlash: true`) and `tailwind: { enabled: true }` when `postcss.config` runs Tailwind. KR7140 now carries the
  file, line and column of the Tailwind directive instead of `0:0`.
- `@krate/auth` Discord with `issuer: "https://discord.com"` stays plain OAuth and checks the RFC 9207 `iss`
  callback parameter against the issuer (a missing `iss` is accepted); a provider option such as
  `authorization: { params: { scope } }` keeps the provider's own URL and scope override instead of
  dropping the endpoint or being overwritten by the default scope.
- A client component or real-React island in a project under a symlinked path (macOS `/var` is
  `/private/var`) gets action references for its `"use server"` imports instead of their server code.
- Real-React islands (react-three-fiber and other reconciler libraries) no longer bundle server-only code. A
  `"use server"` module imported by a client component becomes a reference that posts to the action endpoint
  (its body and what it imports stay on the server), and an unused import of a Node built-in is dropped, as in
  Preact islands. A Node built-in a client component really uses still fails with KR8009, now at the file,
  line and column of the import instead of the island's tag.
- A page can import a `"use server"` function through a barrel file (`export { saveDraft } from "./actions"`)
  without bundling the action's code into the browser; the build used to fail on the action's Node imports.
- Server pages and components can import `useEffect`, `useLayoutEffect`, `useInsertionEffect` (no-ops while rendering),
  `cache` (memoizes by argument identity within one request), `use`, `useId`, `createElement`, `forwardRef`, `memo`,
  `startTransition`, `useTransition`, `useOptimistic` and `useActionState` from `react`; they failed the build with
  "No matching export".
- A `"use client"` page under an async layout is a client boundary of the server tree (server-rendered with its initial
  state, then hydrated) instead of failing the server bundle on `useState`.
- The build summary counts every listed error: a page with several diagnostics counted once, so "30 error(s)"
  headed a log of 53.
- A server module that uses a React package as a namespace value (`import * as Icons from "lucide-react"; Icons[name]`) now gets every export of the package through the boundary instead of an empty namespace; a package whose exports cannot be listed is a build error.
- A page that imports a component from a React package and uses it other than as a JSX tag (`icon={Download}`, `[{ icon: Rocket }]`, `Icon.displayName`) no longer fails with `No matching export in "krate-pkg-boundary:..."`; the package boundary now exports every named import.
- A page under an async layout no longer fails with `No matching export in "krate-pkg-boundary:lucide-react"` when the layout and the page import different icons (or other components) from the same React package; the page and its layouts now share one package boundary with the union of their exports.
- A "use client" component no longer drags server-only code into the browser through a barrel: a project
  module with only declarations at its top level that nothing in the client component uses (a server helper
  re-exported next to the component, a `lazy()` of a server module) is dropped from the client chunks, and
  Node built-ins and native `.node` addons fail the build (KR8009) only when code a client component reaches
  actually uses them, not while the bundler scans an unused re-export.
- `lazy(() => import("./x"))` inside an async page or server component renders the module on the server (the
  build stopped with "No matching export for import lazy"), so a server-only module can be loaded that way and
  no browser chunk is made for it.
- KR8310 (`process.env` read that is undefined in the browser) no longer fires for modules of an async page's
  server tree that no client component bundles; it still fires for the client components and for synchronous pages.
- Build-time `metadata`, `viewport`, `generateMetadata` and `generateStaticParams` evaluation runs only the
  export and what it uses, not the whole page module: a page whose `metadata` is a call no longer loses its
  tags (KR7122) because another import touches `document` at module scope, reads `__dirname`, uses the `Link`
  global or pulls in a native addon (packages in `serverExternalPackages` and native addons stay external on
  the Node fallback). A KR7122 from a layout is reported at the layout's export, never at `0:0`. An
  out-of-memory or crash inside the embedded JavaScript engine (default heap raised to 128 MB,
  `KRATE_JS_MEMORY_MB`) is now an error for that page instead of killing the build.
- `export * from "./x"` in a `"use client"` module no longer fails with KR7114 when `./x` is a local module: it is expanded into the target's runtime exports (a types-only target contributes none), and a component imported through a `"use client"` module (a barrel re-exporting a directive-less file) is a client component for that import, as in Next.js. The remaining KR7114 case (a package or a cycle) prints its hint without doubled quotes.
- Inline `"use server"` actions declared inside a callback of an async server component (a `.map` row
  action capturing the row) no longer fail with KR7001. The error for a capture in a non-async component
  now names the variable, and a value that cannot be sealed reports the action's `file:line:col`.
- Inline `"use server"` actions in a sync component (`function DeleteButton({ id })`) that captures a prop
  now work when the page renders per request (async page or layout, `dynamic = 'force-dynamic'`, ISR or
  SSR); KR7001 remains only for a prerendered page, with a message saying so.
- `lazy(() => import("./X").then((m) => m.X))` now builds like the `({ default: m.X })` form instead of
  failing with KR4001, and `krate migrate nextjs` drops the whole `next/dynamic` options object even
  when it contains `loading: () => <div>{...}</div>` or other nested braces.
- A page whose `export const metadata` is a function call (`pageMetadata(...)`) and that has
  module-level JSX no longer
  fails build-time metadata evaluation with "React is not defined", so its `<title>` and meta tags are kept; the KR7122
  warning now names `metadata` or `generateMetadata` and points at the export's line.
- A component-local `const` holding plain JSX (`const intro = <p>Hello <b>there</b></p>`) no longer
  makes a static page ship the runtime and an empty hydration script; JSX with handlers, refs,
  spreads or components still hydrates.
- An SSR 404 page (and any page rendered per request) whose dynamic attributes read server values
  (`href={env.HOME}`, `className={...}`) no longer loads the runtime and a hydration script that
  carried the server code, including on Cloudflare. The router also removes its inline
  speculation-rules script when a header CSP blocks it.
- An `error.tsx` below an async layout (the shape `krate migrate nextjs` produces for a Next.js route
  group) no longer fails the build with `KR7101`: it is the page's error boundary, rendering inside the
  layout (status 500, no-store) when the page throws. Only a `template.tsx` below an async layout still raises `KR7101`.
- Middleware keeps working when a module it imports has a top-level `config` (or `middleware`) of its own:
  the embedded runtime now reads the bundle's export map instead of global names, so a renamed export no
  longer overwrites the helper and answers 503 "not a function".
- A component that renders `{children}` in more than one place (`<Shell twice><Probe /></Shell>`) gives
  each copy its own hydration keys, so every copy hydrates instead of only the last one.
  Children with client state rendered once per loop iteration, or more than 8 times, now report
  warning KR8323 instead of silently hydrating only one copy.
- A component that holds state (`createSignal`, `useState`), passed as a JSX prop (`<Shell slot={<Probe />} />`), no longer fails the build with KR8352: it renders its initial state and hydrates like any other instance.
- A JSX prop that holds a component with state (`trigger={<Button />}`) now renders that component's initial state into the server HTML when the receiving component has state of its own too; a prop the receiver renders in two places warns with KR8354, since only one copy can hydrate.
- `krate migrate nextjs` places the imports it adds (`after` from `@krate/runtime/server`, `lazy`, the
  NextResponse shim) below the file's directive prologue, so `"use server"` stays the first statement.
- The `@radix-ui/react-slot` shim exports `createSlot` and `createSlottable`, which recent Radix
  collection, primitive and dialog packages import.
- Unknown extensionless URLs (`/nope`, `/a/b/c`) answer with the site's 404 page instead of a bare
  `404 page not found`, on the Cloudflare, Vercel, Netlify and node targets and in `krate serve`,
  whatever the request's `Accept` header says; with `trailingSlash: "always"` an unknown `/nope` first
  redirects to `/nope/`, like a page.
- A page rendered per request (SSR, ISR, an async page, the SSR 404/403/401 page) that has no state, event
  handler, client island or server action form loads no runtime and no hydration script, and
  expressions on such a page that read no signal are no longer re-run in the browser, so server code
  (`return env`, process env reads) stops reaching the client script and blanking server-rendered text.
- A component-local `const` with a build-time value (`const label = 'x' + 'y'`) no longer makes a fully
  static
  page ship the runtime; it is baked into the HTML like a module-scope constant.
- Two modules that export the same name and are both re-exported by a barrel (`export { dup } from
  './a'`) keep their own binding: each importer calls its own `dup` instead of whichever module came
  last. `KR7116` now only reports clashes that cannot be renamed (`export *`, the page module,
  `import()`, "use client"/"use server" modules, alias exports).
- KR7116 (a name exported by two modules that cannot be renamed) is reported once per build instead of
  on every page, names the importing modules, and no longer fires for a package export that is bundled
  apart from the project.
- KR7101 no longer says "a error", and the diagnostic points at line 1, column 1 of the offending file
  instead of 0:0.
- `site.htmlAttributes` and `site.bodyAttributes` accept JSX names: `className` is written as `class`,
  `htmlFor` as `for`.
- The build-time `data-krate-no-base` marker (from `<Link basePath={false}>` or a plain anchor) is no
  longer left in the emitted HTML; the link stays unprefixed.
- `.ts`, `.mts` and `.cts` files are never lexed as JSX, so `a < b || c > d` in a plain TypeScript file
  (including a workspace package outside the project root) no longer fails the build.
- `import "server-only"` works in every server context (build-time passes, metadata routes, middleware,
  actions, route handlers), and CommonJS dependencies that `require` Node built-ins load in Node bundles
  through a `createRequire` banner.
- One build reports every server-action (`KR7004`), metadata-route (`KR7130`) and page error instead of
  stopping at the first.
- JSX held in module-level or component-local constants, and JSX passed as a prop (single, array,
  reading the caller's values, into a stateful component), is rendered into the HTML. It used to come
  out as an empty slot or fail with `KR8352`.
- A constant holding JSX, or an array or object of JSX, passed as a prop (`<Card body={intro} />`,
  `<LegalDoc sections={sections} />`) is rendered into the HTML instead of failing with `KR8352`.
- A `fetch(..., { cache: "no-store" })` in client code no longer turns the page into SSR.
- SVG types accept `xmlns`, `xlink:*`, `xml:space`, filter and gradient elements and event handlers.
- `<Head>` inside a component no longer throws `Head is not defined` on SSR pages, and Head content from
  island components reaches prerendered pages (the last `<title>` wins, as at request time).
- A prerendered page whose only stateful component sits in `<Head>` ships no hydration JavaScript.
- `/404` and `/404.html` answer with the 404 page and status 404 instead of redirecting.
- A symlinked workspace package with TypeScript source loads in the Node server output.
- A middleware or API bundle whose last top-level statement evaluates to a BigInt no longer fails
  to load with "Do not know how to serialize a BigInt". Bundled crypto libraries produce one.
- The generated types of a Go host signal say `T | undefined`, as for `@host` TypeScript signals: it
  reads `undefined` until the host sends the first value, which pages typed as `T` crashed on.
- An aliased export (`export { remoteOnEvent as onEvent }`) and another module's declared export of
  the same name no longer meet in the page scope: the page's `onEvent` imported from one module
  used to call the other one. The declaring module moves to a private name.
- Two client navigations in quick succession no longer leave an unhandled "Transition was skipped"
  rejection on the page: the router also handles the `ready` promise of a view transition the
  newer navigation skipped.
- Module constants are declared in the order their initializers need: the name after a dot
  (`getClient().signal`) no longer counts as a read of a constant called `signal`. That false
  dependency put `const signal = hostSignal.signal` from `@krate/app` before `hostSignal`, so
  pages importing `@krate/app/window` threw on load (the `examples/native-views` views never
  opened).
- A named `async function` used as an event handler keeps `async` in the hydration code (it
  was emitted as a plain function, so `await` was a syntax error).
- A capitalized arrow constant imported by a page and used in a handler is declared once (the
  page script declared it as both `var` and `function`, which does not parse), and an arrow
  function that is an operand of `??`, `||` or another operator is parenthesized.
- Binary data crosses between Go and the embedded QuickJS runtime as raw ArrayBuffer copies
  instead of base64 text encoded and decoded in JavaScript: request and response bodies
  (buffered and streamed), middleware responses, `fetch` request and response bodies,
  `crypto.subtle.digest`/`sign`, `crypto.getRandomValues` and multipart parsing. A 1 MiB binary
  request body now takes about 1.4 ms instead of 1.8 s, a 1 MiB response about 3 ms instead of
  1.2 s. The VM memory limit grows only when a handler reads the body, by what that read needs,
  and a pooled worker collects the body's garbage before serving the next request.
- `Response.error()` in the embedded API runtime threw a `TypeError`.
- Runaway recursion in the embedded QuickJS runtime (an API route, middleware, `krate.config.ts`)
  exhausted the Go stack and killed the process instead of throwing. `KRATE_JS_STACK_KB` now
  defaults to 16 (about 16,000 nested calls) and is capped at 32.
- Timers in the embedded API runtime ran every due callback in one batch, so promise callbacks
  queued by one `setTimeout` ran after the next timer instead of before it, unlike Node.
- `basePath` now reaches every URL the compiler emits. Imported assets, generated CSS `url()`s,
  dynamic `import()` chunks and workers used to 404 on static hosts, as did Markdown links,
  convention OG images, `llms.txt` and feed links. Deploy adapters write rules for the prefixed
  paths, and speculation rules exclude the prefixed `/api` and `/__krate`.
- Redirects under a base path no longer leave the site. Config redirects, `redirect()` and route
  handler `Location` headers used to drop the prefix, costing an extra hop for GET and failing
  for POST.
- `new URL(rel, import.meta.url)` threw in page scripts, because the substituted URL was not
  absolute.
- `krate migrate nextjs` closes the gaps a production Next.js 16 migration found: it migrates
  `proxy.ts` as middleware and lists root and `src/` scripts it does not migrate; it never
  emits a looser rule for a redirect, rewrite or header with `has`/`missing` (each is a manual
  item) and warns on duplicate rules; it translates the static entries of a partly computed
  `headers()` and says when CSP or HSTS were not migrated; every untranslated `next.config` key
  (`output`, `transpilePackages`, `serverExternalPackages`, `outputFileTracingIncludes`,
  `loadEnvConfig`, computed `images.remotePatterns`, ...) gets its own report line; route
  handlers outside `app/api` keep their public URL through a generated rewrite; static
  `icon.*`/`apple-icon.*` become public files with a head link; `instrumentation.ts` and inline
  `"use server"` functions (`KR7001`) are manual items; `--verify` checks that `@krate/core`
  resolves before writing anything; and the generated config no longer sets `entry` to an
  arbitrary page.
- A config rewrite whose destination is an `/api` route is answered by the API handler. It
  returned 404.
- Errors thrown during a page's first render reach the dev overlay and `/__krate/state`. The
  overlay loads after the page script, so it missed them; the page head now buffers them.
- Importing `krate/content` with no collections configured says so, instead of telling you to
  install a package called `krate`.
- Scaffolded projects include `@types/node`, so `process.env` in an API route typechecks.
- `cond ? <A x /> : <A y />`, ternary chains and early returns of one type keep one instance of a
  stateful component and switch its props, so state, typed input, refs and mount effects survive
  the flip, as in React. Different `key`s still remount.
- A value in a child component's signal could print its own identifier name into the HTML, as
  in `createSignal(initial)` rendering `initial`. A value the build cannot know now renders
  empty until hydration.
- CSS scope handles passed as props threw a `ReferenceError` on page load. Handles now reach
  their triggers and panels at any depth and through `{...props}`.
- An omitted prop rendered a same-named module constant instead of its default or undefined.
- Renamed and nested destructured parameters failed to build, rendered empty values, or threw
  in the browser. A signal passed through a pattern the build keeps destructured now warns.
- `<a download>`, `download={true}` and `capture={true}` were dropped from the HTML.
- Pages with two or more shadcn components built on `radix-ui` failed with `KR8321` or a false
  "recursive component" error. Aliased imports from compiled packages are no longer confused
  with same-named local components, and `import { Slot } from "radix-ui"` is Krate's native Slot.
- React islands build and server-render under Preact 11. The "Preact is not installed" message
  no longer appears when it is installed.
- `[param]` pages that render a component with a signal no longer fail with "unresolved
  identifier createSignal".
- A blog `[slug]` page no longer puts other posts in client JS, in the fallback page or in
  common shapes such as `const posts = getCollection(...)`, helpers, destructured params and
  arrow components. `KR8810` reports entry count and size, including for generated pages.
- 0.4 projects with `baseUrl: "./src"` and `./src/*` path targets build with one `KR7125`
  warning. `krate fix --apply` clears it.
- The Node API sidecar receives `.env` values, and API routes and middleware see `NODE_ENV`.
- The page build cache no longer replays HTML after `.env` or `KRATE_PUBLIC_*` changes.
- `KR8310` no longer fires for async server components, and `KR8007` no longer fires for a
  tag that only starts with a same-file component's name, such as `<Popover>` beside `P`.
- BigInt children render as text instead of throwing, and function values in a runtime spread
  are no longer written as attributes.
- `Dialog`, `Sheet`, `Popover` and `DropdownMenu` parts without a `value` open each other.
- A throwing effect cleanup no longer stops later cleanups or queued effects, and teardown
  errors are logged.
- CSS-signal widgets keep their keyboard and ARIA enhancer after a client navigation.
- Invalidating the prefetch cache drops prefetches in flight, and a hash step cancels a loading
  navigation.
- Components suspended on `use()` no longer mount after you navigate away.
- Effect order for components in server-rendered rows matches React, and keyed moves no longer
  fire `onBlur` or `onFocus`.
- In `krate dev`, a browser error no longer hides a failing build from `/__krate/status` or from
  tabs that connect later.
- Stopping the server as the Node sidecar starts no longer races, and cannot leave it running.
- `krate deploy --target <unknown>` fails before building, flags accept `--flag=value`, and a
  flag missing its value is named. `krate doctor` warns when `@krate/core` and the binary differ.
- Unknown keys in `checks` and unknown built-in rule IDs print a config warning with the nearest
  name. A syntax error in a file imported by `krate.config.*` reports `file:line:col`.
- `create-krate-app` and `create-krate-docs` exit 1 when no project name is given, and name the
  project after its directory for `.`.
- A failed release can be re-run, since versions already on npm are skipped. A pre-release
  identifier npm cannot use as a tag fails at the start, and a stable patch lower than `latest`
  no longer moves `latest`.
- Compatibility matrix rows backed by CI tests read "Supported" instead of "Beta".
- `site.htmlAttributes: { className: 'dark' }` (and `bodyAttributes`) written in `krate.config.ts` now
  emits `class="dark"`; the config loader lowercased the key to `classname` before the JSX name was mapped.
- A `Cache-Control` set by middleware or a `headers` rule is kept on pages rendered per request instead of
  being replaced by `no-store` (`krate serve` and the Cloudflare, Vercel, Netlify and node targets). The
  default stays `no-store`, and error pages, renders that read request state and actions keep it forced.
- `krate migrate nextjs` lists `preact` as a manual item with the exact install command when the app uses
  React and does not depend on it (`--update-package` adds it), instead of leaving the first build to stop
  with KR8009.
- KR7116 (two modules export the same name and it cannot be renamed) is reported once per build as the
  changelog says; it was reported again for every page whose set of importing modules differed.
- Syntax highlighting of `ts`, `tsx` and `typescript` code no longer marks the brackets of a type
  argument list as errors: in `createSignal<Task[]>([])` the stock lexer read `<Task` as a JSX tag and
  rendered `[` and `]` as error tokens. Type arguments and generic arrow parameters are now plain
  punctuation, and JSX after a generic call still highlights as JSX.
- CSS signals: a setter called from an event other than `onClick` (for example `onMouseEnter`) used to
  build with the handler silently turned into a click. It is now a build error that points to
  `createSignal`, as are extra event handlers on a CSS trigger (destructured or `{...scope.trigger()}`),
  which were dropped without a trace.
- Krate Native: `sdk/os` builds on platforms outside Linux, macOS and Windows (such as `GOOS=js`); the
  locale helper was only compiled for Linux and macOS.
- Server components (`// @server`): a wrapper component that renders `{children}` no longer drops
  them when they include an interactive component. The children rendered empty, or failed the build
  with KR8352 on a `generateStaticParams` page. An interactive component rendered by a server
  component now gets its props in the browser: they were never registered, so `props` was
  `undefined` after hydration. Only the props its client code reads are sent, as the values the build
  computed.
- Auth: an `auth` block in `krate.config.ts` that only sets options such as `pages`, `session` or
  `trustHost` (with the providers defined in code, as credentials providers must be) now reaches the
  runtime; it was validated and then dropped. The block also reaches server-rendered pages, dynamic
  metadata routes and deploy server bundles, not just API routes, middleware and server actions.
- Embedded API runtime: `crypto.subtle` supports PBKDF2 (`importKey`, `deriveBits`, and `deriveKey`
  to an HMAC key) and raw `exportKey` of extractable HMAC keys, matching Node byte for byte.

### Security

- Krate Native: a page could take over a permission scope by naming one of its views after the
  window id `window.open` would hand out next. The window then shared the id, and closing it removed
  the scope of that id, leaving the view with every permission of the app. Window ids now skip ids
  that views hold, and an id is claimed atomically when it is chosen, so two concurrent `addView`
  calls with one id can no longer make the losing call drop the winner's scope. See
  `packages/native/SECURITY_REVIEW.md`.
- Krate Native: a stream started from one view (window events, remote requests, media requests,
  port messages, ...) could be opened by any other view, since stream ids are a counter; a view with
  an empty scope could read what the producer emitted with the starter's permissions. A stream is now
  bound to the native view that started it. Plugin signal gates now check the native view instead of
  the `x-krate-window` header the page sets.
- Krate Native: `startWorker(name, { env })` no longer accepts variables that change how a runtime or
  the dynamic loader loads code (`NODE_OPTIONS`, `LD_PRELOAD`, `DYLD_*`, `BUN_*`, `DENO_*`, `PATH`,
  ...) or the shell's own `KRATE_*`: a page with the `worker` permission could run arbitrary code with
  `NODE_OPTIONS=--import=data:...`.
- Krate Native: the prebuilt-shell distributable (`<productName>` with `app/` next to it) refuses
  `--dev` (unless built with `native.debug`) and another app directory on its command line, which let
  anyone who could start it run their own code or drive its pages under the app's signature,
  keychain items and camera or microphone consent.
- Krate Native: the single-instance socket falls back to a private `~/.krate-run` directory before the
  shared temporary directory when the runtime directory path is too long.

### Known issues

- Under Preact, an uncontrolled Radix Tooltip closes right after it opens, and a Dialog opened
  from inside a Popover dismisses the Popover. Both come from how Preact orders effects and
  handles portals, and reproduce without Krate. The React compatibility guide has the affected
  components and tested workarounds.

## 0.5.0-beta.3 (2026-11-06)

### Breaking

- A middleware file with no handler is a build error (`KR7143`), and a server running such a
  module answers 503.
- `krate serve` and `krate start` refuse to start when `manifest.json` or
  `.krate/api-routes.json` is corrupt, as they already do for `server-manifest.json`.
- `viewTransitions` and `ppr` take effect. They were ignored on the normal config path, so a
  setting left in a config can change output.

### Fixed

- Security: middleware exported as a default function runs in every runtime. The Node, Bun and
  Deno sidecars and the serverless adapters skipped it, and any auth check with it.
- A corrupt `manifest.json` no longer reads as "no middleware recorded" or "no closed routes".
  A later rebuild that leaves it unreadable logs the error and keeps the last good segment index.
- `@krate/core-<platform>` packages are published with an executable compiler again. In
  `0.5.0-beta.2`, `krate` failed with `spawn .../bin/krate EACCES` on every Linux and macOS
  install, because pnpm packs a file outside `bin` as `0644`. The release gate now packs each
  package and checks the mode, and the wrapper restores a lost exec bit on an installed
  binary. Until you upgrade, run `chmod +x node_modules/@krate/core-*/bin/krate`.
- `@krate/core` has no `postinstall` script any more, so npm's script gating has nothing to
  warn about. It only printed a message; a missing or unusable compiler now gets a hint when
  `krate` runs.

## 0.5.0-beta.2 (2026-11-05)

### Breaking

- More builds that used to ship broken output now fail, each with a file and a fix:
  an element type that cannot be resolved (`KR8320`), a member tag that names no
  component (`KR8321`), a `@static`/`@server` page reading a module value that top-level
  code changes in a way the build cannot run (`KR8322`), an `<Icon>` that cannot be
  resolved (`KR8840`, so offline builds need `.krate/cache/icons`), a `generateStaticParams`
  entry with a missing or unsafe param or a duplicate path (`KR7142`), malformed
  frontmatter, and a CSS, JS, runtime, chunk, manifest or image file that cannot be written.
- A syntax error in `krate.config.*` fails with `file:line:col`, including in `extends`
  bases; text after `export default { ... }` used to be ignored. The static config
  fallback rejects wrongly typed nested values. `checks.failOn` accepts only `"error"` or
  `"warning"`, non-string `checks.ignore` and `checks.custom` entries are errors, and
  `--config <path>` fails when the file does not exist on every command that takes it.
- `krate serve` and `krate start` refuse to start when the build recorded middleware and
  `.krate/middleware.js` is missing, or when `server-manifest.json` is corrupt. Rebuild
  older `dist` folders to get the middleware record; without it the server only warns.
- Importing `.scss`, `.sass`, `.less` or `.styl` is a build error (`KR7123`, Krate
  has no compiler for them); the styles used to be dropped silently. Importing a name
  `@krate/runtime` does not export is a build error too (`KR7124`); it used to fail
  in the browser with `x is not defined`.
- Builds that used to pass and ship broken output now fail: a `@server`, `@static` or
  `@runtime` component with state, effects or event handlers (`KR7110`), a component
  whose tier sources disagree (`KR7115`), and a higher-order component Krate cannot
  inline (`KR8030`). `serverDirs` and `runtimeDirs` now match project-relative paths
  as documented, so components in those directories are server or runtime components
  (and are checked as such).
- A page that renders inside an error boundary no longer disables layout
  persistence (the runtime tears down class-component owners by route scope).
- Content collections: `date` fields must hold an ISO date (a validation error
  otherwise), two entries with the same slug (`a.md` and `a.mdx`) are an error,
  enum fields are typed as unions, and fields with a `default` are no longer optional.
- Static pages no longer load the shared runtime chunk when other pages of the site
  have islands (26.1 KB gzip, 17.8 KB with `spa: false`, saved per static page). A
  site with no islands already shipped none.
- Behaviour changes for servers behind a proxy or with middleware are listed under
  Security: matcher-less middleware runs on URLs with a static extension, and
  `server.trustProxy` reads `X-Forwarded-For` from the right.

### Added

- Metadata routes: `sitemap.ts`, `robots.ts`, `manifest.ts`, `opengraph-image` and
  `twitter-image` files in the pages directory, the same shape as Next.js, including per-segment
  and per-`generateStaticParams` image files. `ImageResponse` (`@krate/runtime/og`) draws a real PNG at
  build time in pure Go (flex layout, text and fonts, colours, gradients, images); anything it cannot
  draw is a build error (`KR7130`-`KR7133`). The image URLs reach `og:image` and `twitter:image`
  automatically, a metadata file wins over a plugin, and `krate migrate nextjs` maps all of it natively.
- The Cloudflare bundle no longer imports `node:net`, `node:tls` or `node:fs/promises` (the Redis
  cache adapter and the local image reader are left out of it); `cache.adapter: "redis"` on the
  cloudflare target is a build error that says to use your own HTTP cache adapter or another target.
- `<meta>`, `<link>`, `<script>` and the title inside `<Head>` of an async page or
  async server component are in the `<head>` of the first response bytes in every
  request-time mode (SSR, ISR, streaming, async components), in `krate start` and the
  portable handler alike. They used to render in the body, where crawlers ignore them.
  A page tag replaces a baked layout or config tag with the same `name`, `property`,
  `http-equiv`, `charset` or canonical link; a `<Head>` inside a Suspense region that
  streams out of order is applied by the region script and logs a warning, because the
  head had already been sent. A page title is added when the shell has none (it used to
  be lost), and `<script>`/`<style>` text in a request-time render is no longer entity
  escaped, so JSON-LD is valid.
- Go components: `kr.Request` has recording accessors `Header`, `Cookie`, `QueryValue`
  and `Param`. A runtime Go component cached with `revalidate` is keyed on the values it
  read through them (like `Vary`), so visitors with different cookies never share a
  render and an unrelated cookie, header or query key no longer splits the cache.
- The Docker target writes a multi-stage Dockerfile: the runtime image has only the build
  output, the server parts of `.krate`, the config and production dependencies (no
  sources, dev dependencies or Go toolchain), runs as `node` and keeps the healthcheck.
  `--build-arg KEEP_DEV_DEPS=true` keeps dev dependencies. A small SSR + API + action
  project went from 543 MB to 419 MB (329 MB of it the base image).
- `KRATE_FLASH_SECRET` sets the key the no-JS flash cookie is signed with, for the Go
  host, the action sidecar and the portable handler (see Security).

- `new Date()`, `Date.now()`, `Date()` and `Math.random()` have a build-time value. In a static
  or server component they are the time of the build (`SOURCE_DATE_EPOCH` fixes it, and makes
  two builds of the same sources byte-identical); in a client component the static HTML shows
  the build value and the browser computes it again on hydration. Dates are evaluated in UTC with
  the en-US locale, so a build does not depend on the machine: deterministic parts (`new Date(ms)`,
  ISO strings, `Date.UTC`, `getUTC*`, `toISOString()`) fold everywhere, and anything that reads the
  local zone or locale (`getHours()`, `toString()`, `toLocaleDateString()`) keeps its client binding.
  The build-time interpreter has a `Date` (getters, setters, parsing, `toLocale*String` for
  en-US), `Map` and `Set`. Docs that said `new Date()` has no build-time value are updated.
- The build-time interpreter's `arr.entries()`, `arr.keys()`, `arr.values()` and the `Map` and
  `Set` equivalents are real iterators (`.next()`, `.toArray()`, `.map()`, ...), no longer arrays,
  and work with `for...of` (including `for (const [i, v] of ...)`), spread, `Array.from` and
  destructuring. The differential test against Node covers 260 more expressions and 1,700
  `toLocale*String` cases.
- Tailwind `@utility`: `--modifier()` works (`name-VALUE/MODIFIER`), including the typed
  forms (`--value(--color-*, [color])`, `--value(integer)`, `--value([length])`,
  `--modifier(number)`, `--default()`), and nested rules, `@media`, `@supports`,
  `@layer`, `@variant` and `@apply` inside a utility body no longer warn. Unresolvable
  declarations are dropped like Tailwind v4 does, custom `@theme` namespaces
  (`--tab-size-*`) work in `--value()`, and `@utility` arguments Tailwind rejects warn.
  Output is compared with Tailwind 4.3 in a golden test.
- `<Activity mode>` (children stay in the page and keep state while hidden; effects clean
  up and run again), `<ViewTransition name default>` (names its element child for the
  router's view transitions) and `useEffectEvent`, with `unstable_` names accepted. Props
  with no effect warn (`KR8031`). New diagnostics: `KR8030`, `KR8031`.
- Code follows the colour mode. `markdown.codeTheme` takes `{ light, dark }` (a plain
  name still means one theme for both modes) and defaults to `github` in light and
  `github-dark` in dark; one stylesheet serves system preference and `data-theme`,
  switching needs no JavaScript, and the HTML keeps one span per token. `<Code>` and
  fenced blocks no longer assume a dark surface: with a light theme the text was
  near-invisible (`#fafafa` on `#f7f7f7`), and the copy button hover was white on any
  background. An unknown theme name warns (`KR7150`). `@krate/base-docs-theme` code
  blocks now follow the page's mode (light blocks in light mode) with AA colours.
  Override the surface with `--krate-code-bg` / `--krate-code-text`.
- Code that changes at run time is highlighted. `<Code lang="ts">{signal()}</Code>`
  rendered plain text; it now shows the new text at once and highlights it after
  120 ms (unchanged text is left alone), and an SSR or ISR page highlights code that
  only exists per request. Both run chroma's own lexers, exported from the binary's
  chroma as small tables and run token for token (identical markup to the build, in
  light and dark): the tokenizer (2.3 KB gzip) and the language's tables (0.4 to 8.6
  KB for the 16 shipped languages) are separate chunks written only for the
  languages a page uses and loaded on first use, and a page without such code ships
  none of it. `highlight: { languages }` lists languages for a variable `lang`;
  `krateHighlight(code, lang)` highlights on demand; `highlight(code, lang)` is in
  `@krate/runtime/highlight`. Text over 64 KB, a line over 2,000 characters or more
  than 400 ms of work stays plain. A direct `<SyntaxHighlight>{signal()}</SyntaxHighlight>`
  no longer freezes the signal's first value. A language outside the shipped list
  warns (`KR7151`).
- `krate fix` repairs the 0.4 template's `tsconfig.json`: `"baseUrl": "./src"` with
  `"@/*": ["./src/*"]` can only mean the project root, so it sets `baseUrl` to `"."`
  (`KR7125`). The edited file also builds on 0.4. The build error for an alias that
  does not resolve names this command.
- Tier decorators: `@server`, `@static`, `@runtime` and `@client` can go directly on
  a function, class or const. On a file's default export or only exported component
  they classify the whole file, like a `// @server` comment; elsewhere they classify
  one component. Misplaced ones fail with `KR7115`. They work in `.js` and `.jsx`
  files too, and a decorator on a function or const wins over a same-named binding.
- `krate typecheck` runs `krate types` and `tsc --noEmit` without the errors `tsc`
  reports for tier decorators, and the new `@krate/ts-plugin` does the same in
  editors. Scaffolds use both.
- Libraries built on React hooks now work. A module that calls a hook of an npm React
  package (zustand, react-hook-form, SWR, TanStack Query, a custom hook wrapping one)
  is bundled for Preact and rendered as an island: server-rendered, hydrated, and
  sharing one store per page. A layout or server page that needs one fails with
  `KR8013`. See "Libraries built on React hooks" in the React compatibility guide.
- CSS-in-JS: styled-components, `@emotion/styled`, emotion's `css` prop (with
  `/** @jsxImportSource @emotion/react */`) and MUI run as client-only islands. A
  `css` prop without emotion's runtime warns (`KR8014`).
- `client:visible` and `client:idle` on an island's root tag defer mounting (and the
  chunk download) until the island is near the viewport or the browser is idle. A
  directive on anything else warns (`KR8012`).
- Islands compile project modules with Preact's JSX runtime even when `tsconfig.json`
  sets `jsxImportSource` to `@krate/runtime`.
- `src/pages/data.json.ts`, `feed.xml.ts`, `robots.txt.ts` and similar build as files:
  `GET` runs once at build time and its body is written to the output, instead of an
  empty HTML shell (`KR7121` for failures).
- A page's `export const metadata` (or a `generateMetadata` that returns a literal)
  becomes head tags; an explicit `<Head>` still wins. Values the build cannot read
  warn (`KR7122`). `src/pages/api/*.ts` warns (`KR7120`) that API routes live in
  `src/api`, instead of building an empty page.
- `krate deploy` runs server features on more hosts. A portable server handler
  (`@krate/runtime/server-handler`) is bundled with the build data into one module
  for `--target node` (`dist/.krate/server/server.mjs`, no Go binary), and for `vercel`
  (Build Output API v3), `netlify` (Functions) and `cloudflare` (Workers with static
  assets) instead of refusing projects with SSR/ISR/API routes/actions/middleware. A
  request matrix checks the node target against `krate start`. Go API routes, Go
  components and sidecars are refused with a hint to use Docker. Caches are per
  instance on the serverless targets, so `revalidatePath`/`revalidateTag` reach only
  the instance that handled the request (reported under `skipped`). They also serve
  per-segment not-found and error pages and run middleware for prerendered pages
  (Vercel and Netlify route page requests to the function, assets stay on the CDN).
  The error digest is the same value on every host. `--target docker` runs as the
  `node` user and adds a `HEALTHCHECK`; the Cloudflare entry trusts `X-Forwarded-*`
  only with `server.trustProxy`.
- Per-segment not-found and error pages: `404.tsx`/`not-found.tsx` and
  `error.tsx`/`500.tsx` in any pages directory. The nearest not-found page answers
  unmatched URLs, closed dynamic params and `notFound()` (404, inside the segment's
  layouts); the nearest error page answers uncaught server errors (500, sanitized
  message plus a digest, never cached) and is a client error boundary around the
  segment with `reset()`. Two files for one role, or a segment page in a `@slot`, are
  build errors (`KR9001`, `KR9002`). The Next.js migrator maps nested
  `not-found.tsx`, `error.tsx` and `global-error.tsx` to native files.
- `krate.config.ts` and plugin hooks see shell environment variables and `NODE_ENV` in
  `process.env`; `fs.existsSync`, `process.cwd/argv/platform`, `__dirname`,
  `__filename`, `module.exports` beside imports, `node:os` and a small `Buffer` are
  provided. A Node built-in the sandbox lacks fails with its name, also when imported
  without the `node:` prefix.
- `krate migrate nextjs` translates the static keys of a `next.config.*` even when
  another key is computed, accepts `async redirects()`, `rewrites()` and `headers()`
  that return a literal array, explains `revalidate`/`dynamic`/`dynamicParams` on
  pages and flags them in layouts, lists every `package.json` change, pins `@krate/*`
  to the running compiler version, and marks the files `--apply` would overwrite in
  the dry run.
- `create-krate-app` and `create-krate-docs` pin every `@krate/*` dependency to their
  own version (`^x.y.z`, or the exact version of a prerelease) instead of `latest`.
- `krate version` reports the native binary instead of the npm wrapper, and warns when
  the two differ. Backslashes in tsconfig `baseUrl` and `paths` are normalized, so a
  config written on Windows resolves on Linux and macOS. A bare import that `paths`
  and `node_modules` cannot satisfy is tried against `baseUrl`, and the package.json
  `browser` field is honoured for client builds.
- Relative images in markdown, MDX and content collections (`![x](./pic.png)`) are
  copied to `/assets/` with a hashed name and linked there, under `basePath`. Fences
  with `{1,3-5}` highlight those lines on pages as well as in collections, titled
  fences keep their header inside asides, and `mdx`/`astro`/`prisma` are highlighted.
- Docs themes: a theme can set `titleSlot: true` in its `defineDocsTheme` descriptor to
  receive the page's leading `<h1>` as `titleHTML`. `@krate/base-docs-theme` marks the
  current nav link with `aria-current` (`SiteNavLink.match: "exact"` limits a link to its
  own page), takes a footer brand block (`footerBrand`), and labels the search shortcut
  with the platform's modifier (`Ctrl K`, or the command key on Apple devices).
- Components: `OTPField` edits the visible digits (Backspace, paste, autofill) and
  submits under `name`; the searchable `Select` and `Command` are keyboard operable
  comboboxes; `ContextMenu` opens from the keyboard; `Tooltip` and `HoverCard` are
  linked with `aria-describedby`, close on Escape and take `asChild`; `Pagination`
  links use `param` and keep other query parameters; `Checkbox` and `Switch` are native
  inputs with `name`, `value`, `defaultChecked`, `disabled` and `id`; every component
  takes `class`/`className`; modal `Dialog`, `AlertDialog` and `Sheet` dim the page,
  make it inert, lock scrolling and close on an outside click; `Form.Field` links its
  description and error to the control and marks it `aria-invalid`; `Card` titles are
  headings. `<Icon>` sizes to the text (`1em`), keeps a solid icon's `fill` and maps
  `size={n}`. Focus rings use one colour.
- Tailwind: `shadow-xl/20`, `drop-shadow-xl/50`, `inset-shadow-*/n`, `text-shadow-*/n`,
  `bg-size-[...]` and `bg-position-[...]` are generated.
- A slot with no build-time value and no client code to fill it warns (`KR8011`)
  instead of rendering empty silently. A decorated class component always warns
  (`KR3011`). `Tabs`, `Accordion` and other zero-JS components built from a `.map()` over
  a value that cannot be read at build time warn with `KR8820`.
- JS plugin hooks and custom check rules are much cheaper on large pages: the page, AST
  and hook context are passed as JSON, and only when the plugin implements the hook.
  `examples/` builds in about 6 s cold (was about 12 s) on a loaded machine. The docs
  table of contents indicator measures layout once and draws when the page is idle.
- `export default () => <div />`, `export default memo(...)` and
  `forwardRef(...)` are components (they built to an empty page), and a tier
  decorator above them applies to the file's default component.
- server component regions are cached by the query keys they read, not the
  whole query string, so random query values no longer fill the region cache.
- `@apply` takes variants (`@apply hover:underline md:flex`) and
  descendant utilities (`space-x-2`), expanded as CSS nested rules, and
  functional `@utility name-* { ... --value(...) / --spacing(...) }` is supported.
- `Slider` takes `onChange` and `onInput`. A handler on an optional prop the
  call site does not pass binds nothing, so only the sliders that pass one
  hydrate.
- Providers in layouts reach React-library islands. A `QueryClientProvider`,
  react-redux `Provider`, `ThemeProvider` or a `Providers` component of the
  project that a layout wraps around `{children}` is lifted out of the layout
  and rendered around every island of the pages under it: server-rendered and
  hydrated inside it, one client/store/theme for all islands of the page, nested
  layouts composing (the inner provider wins). Props can be literals, imports,
  module-level values or constants the layout computes (`useState(() => new
  QueryClient())` with no setter). A wrapper that cannot be lifted is reported:
  `KR8015` when its props read the layout's `params`, a signal or a state setter,
  `KR8016` when it renders markup of its own. It used to fail with "No
  QueryClient set" in the browser.
- Island state survives client-side navigation. The island entries of all pages
  are bundled together with code splitting, so a module several pages import (a
  zustand or Redux store, a query client and its library) is one file with one
  instance: the same store and value after navigating, going back and going
  forward, and a leaving island unmounts and releases its subscriptions. The
  island entry is now `chunks/island_<id>.js`, revalidated on each visit, with
  immutable shared chunks `chunks/isl-<hash>.js`.
- Islands work in pages rendered per request (`dynamic = "force-dynamic"`, ISR,
  streaming). The Node renderer used to run the island components, fail with
  "Invalid hook call" and silently serve the build-time body (dropping the
  page's dynamic content); the server bundle now stubs each island with its
  placeholder and build-time markup.
- Next.js router hooks are exported from `@krate/runtime`: `usePathname`,
  `useParams`, `useSearchParams`, `useRouter` (`push`, `replace`, `back`,
  `forward`, `refresh`, `prefetch`) and `useSelectedLayoutSegment(s)`. A module
  that imports one reads it live, so values follow SPA navigation, back and
  forward. The static HTML carries the page's own route (`/blog/a` for a page from
  `generateStaticParams`), SSR pages see their request, and the hooks ship as
  their own runtime feature (about 1.3 KB gzip) only when a page calls them.
  `krate migrate nextjs` imports them from the runtime instead of generating
  `src/migrated/next-navigation*.ts`.
- `forbidden()` and `unauthorized()` (and the `forbidden.tsx` / `unauthorized.tsx`
  pages, or `403.tsx` / `401.tsx`) answer 403 and 401 the way `notFound()` answers
  404: the nearest segment page inside its layouts, never cached, with soft
  navigation swapping the page in place. They work in SSR, ISR and streaming
  pages, async server components, server actions and API routes, in `krate start`
  and the portable handler. A statically built page or a layout that calls one
  warns (`KR8604`). The migrator maps both pages and the `authInterrupts` flag.
  API routes that call `notFound()` now answer 404 instead of 500.
- `generateMetadata({ params, searchParams }, parent)` runs for real: at build time
  for static pages (once per `generateStaticParams` entry), per request for SSR and
  ISR pages (next to the render, sharing its fetch cache, tags and `searchParams`
  keys). Layouts export `metadata` and `generateMetadata` too; the chain merges root
  to page in Next.js order (`title.template`, `metadataBase`, wholesale field
  replacement, `parent`), and an explicit `<Head>` still wins. The tags are in the
  first bytes of the head, not patched in by script. A `generateMetadata` that throws
  keeps the page and logs; `notFound()` from it answers 404. `export const viewport`
  is read, and a page's viewport meta replaces the default one. `KR7122` now means
  the metadata could not be evaluated at all (it used to mean "not a literal").
  The migrator keeps `metadata` and `generateMetadata` as written and imports the
  `Metadata` types from the runtime instead of wrapping pages in `<Head>`.
- Concurrent identical cached `fetch` calls in one process share one upstream
  request, so a page and its `generateMetadata` reading the same URL ask it once.
- Shared caches. `cache: { adapter: "redis", url }` in `krate.config` moves the ISR
  page cache and the data cache (`fetch` with `next` options, `unstable_cache`) into
  Redis, so instances behind a load balancer serve each other's pages, and
  `revalidatePath` / `revalidateTag` on one instance refresh all of them (a pub/sub
  message also clears the others' region caches and the Go host's caches; a missed
  message flushes). Redis uses a built-in RESP client with no dependency (Go and
  Node); other stores plug in through the documented `CacheAdapter` interface
  (`cache.adapter` names a module). Every cache call has a timeout and a circuit
  breaker: a slow or dead store costs the sharing, never a request, and per-user
  renders are never written. `createKrateHandler({ cache })` and `krate deploy` carry
  it to the serverless targets (the bundle never contains the URL; it reads
  `KRATE_CACHE_URL` or `cache.urlEnv`).

### Fixed

- The YAML number rule no longer takes quadratic time on a long run of digits in the runtime
  highlighter.
- A data race between island detection and the universal AST transforms on modules shared
  across pages.
- Security: middleware fails closed. A middleware module that disappears after startup
  answers 500 instead of skipping auth, and the Node, Bun and Deno sidecar no longer lets
  requests through when the module fails to import.
- A corrupt server manifest no longer serves frozen build HTML with a 200. A dev rebuild
  that leaves one unreadable logs the error and keeps the last good manifest.
- An effect that throws no longer stops the effects queued behind it. They run, the flush
  completes, and the first error is rethrown.
- Top-level statements that change a module value (`for (...) list.push(...)`, assignments,
  property writes, `Object.assign`, calls to module functions that do so) run at build
  time, so static HTML shows the final value. A statement the build cannot run leaves the
  value unknown, and hydrating components read it in the browser.
- A function prop replaces a function default (`onX = () => "dflt"`); the default used to win.
- `<Tag>` renders the element when `Tag` is a module const, a prop, a prop default or a
  folded condition, and `{ as: Tag = "div" }` receives the caller's `as`.
- `<ui.Button>` from `import * as ui` resolves through barrel re-exports.
- Computed object keys (`{ [K]: v }`) fold in object literals, destructuring, style
  objects, component props and `jsx()` calls.
- `@font-face` rules whose last declaration has no `;` no longer break when `font-display`
  is injected.
- A missing `<Icon>` no longer puts its error text and a local path in the page.
- Krate warns once (`KR7140`) when a Tailwind config, `@tailwind` or `@import "tailwindcss"`
  is present but `tailwind.enabled` is off, and warns (`KR7141`) about unbalanced braces and
  unclosed comments or strings. Each stylesheet is balanced, so one file cannot swallow the next.
- `generateStaticParams` no longer duplicates or empties entries when a value is a number,
  and the logged count matches the pages written.
- Tailwind `@theme` variables stay live like Tailwind v4: utilities, `@apply` and
  `--value()` read them through `var()`, so `.dark { --color-primary: ... }` re-themes
  `bg-primary` instead of doing nothing. A default such as `--color-blue-600` or
  `--spacing` goes live once the project sets it; other defaults stay inlined.
  `@theme inline` and `@theme reference` are inlined.
- Tailwind `bg-(--color-blue-500)` defines the theme variable it reads, `max-w-*`
  honours `--container-*` (`var(--container-md)` is defined too), and `fill-*`,
  `stroke-*` and `placeholder-*` accept opacity modifiers (`fill-red-500/50`).
- Pages built per `generateStaticParams` entry (and dynamic-route templates) now host islands: a
  React-library or package component on such a page used to fail the build with "unknown component"
  or ship a missing island chunk, and `generateStaticParams` failed to evaluate a page whose
  islands import a library that does `import React from "react"`.
- Runtime-bundle regions are keyed on the query keys they read (they were keyed on the
  whole query, so any random value filled the cache), and the page and region caches use
  a segmented LRU: a client requesting hundreds of one-off `[param]` variants can no
  longer flush the pages that were requested twice (plain LRU still lost a hot page to
  512 requests). A request that has a query is rendered, not answered from the cache,
  while no render has shown what the page or region reads (after a restart the entry of
  the bare URL used to answer `?page=2`).

- An imported asset (`import logo from "./logo.png"`) now resolves to its URL through any
  chain of re-exports: `export { logo }`, `export default logo`,
  `export { default as logo } from "./logo.png"`, `export *`, `export * as ns` with `ns.logo`,
  and aliases. They used to render as the bare name (`src=logo`) and fail in the browser.
  KR7126 is kept for reads the rewrite cannot reach.
- Tailwind: functional `@utility name-*` blocks were dropped when the build merged the
  directives found in project CSS, so they never generated anything outside unit tests.
  A hyphen-free `@utility card` is no longer discarded by the class scanner as prose, and a
  class like `w-[red;}x{display:none]` can no longer break out of its rule.
- In production builds a keyed list (`items.map(...)` in a component with state) never
  updated after the first render, because the trimmed runtime dropped the list feature.
  Production builds ship every runtime feature a page's helper calls need, and a test
  checks that every runtime name the emitted code uses is defined by the trimmed runtime.
- A custom hook that takes an argument threw `krateParam is not defined` in production
  builds and stopped every component after it. One component that throws while hydrating
  no longer stops the rest of the page.
- Text, conditionals and lists directly inside `<Suspense>` were never bound; the slots
  of a conditional's inactive branch (`{user && <p>{user.name}</p>}`) no longer run while
  the branch is hidden, which logged a `TypeError` on every load.
- Destructuring with a function or runtime value (`const { fmt } = cfg`) declared every
  name as the whole object, and declared nothing in a page component. A module-level
  destructure read its source before it was declared and aborted hydration. Two
  `const [a] = useState(...)` without setters in one component redeclared
  `__krate_hole1`.
- A component that calls a function prop from an expression (`fmt={(s) => ...}`, render
  props, `children` as a function) rendered nothing and shipped no JavaScript.
  `{open && createPortal(...)}` failed with `createPortal is not defined`; a portal left
  as a call reports `KR8010`.
- Build-time evaluation: `JSON.stringify(value, null, 2)` indented nothing,
  `Number.MAX_SAFE_INTEGER` and `Math.SQRT2` rendered empty, built-in members the
  compiler lacks evaluated to `undefined` instead of staying unknown, `for (let ...)`
  closures shared one binding, and `[...Array(n)].map(...)` rendered one row.
  `Array.from({ length: n }, fn)` renders its rows in the static HTML.
- The HTML minifier collapsed white space in elements styled `white-space: pre*`.
- Build-time evaluation: `lastIndexOf` ignored its position argument (`"abcabc".lastIndexOf("b", 3)`
  gave 4, `[1, 2, 1].lastIndexOf(1, -2)` gave 2), and a standard member the interpreter lacks
  (`arr.splice`, `str.match`) read as `undefined`, so `typeof arr.splice` or `if (arr.toSpliced)`
  folded to the wrong branch; it stays unresolved now. A differential test checks the interpreter
  against Node for 250 expressions.
- Modules on a page shared one namespace, so two files with a private `up`, `Row` or
  `LABEL`, or two default exports named `Card`, showed one module's value for both. They
  are kept apart; `KR7116` is reported only for modules that cannot move (re-exported,
  imported as a namespace, `import()`ed, or "use client"/"use server"). An import from an
  alias like `@server/lib` near the top of a file no longer changes the tier of its
  components.
- `export { Card } from "./Card"` and `export { default as Card }` barrels never loaded
  the module; they resolve now, also through a tsconfig alias. A file beside a
  same-named directory (`Button.tsx` and `Button/`) resolved to the directory; the file
  wins, as in Node and tsc. An asset imported through an alias (`@/assets/logo.png`) was
  emitted but referenced as a bare identifier.
- Minified code with a string right after an identifier or `}` (`import{a}from"./b.js"`)
  and a JSX attribute named `extends` failed to parse. A binding named like a runtime
  name (`export const krateTheme`, `export function h`) lost its export or import name.
  A project component named `Link`, `Head`, `Script`, `Style`, `Icon`, `Image` or
  `Suspense` replaces the built-in. `function Box(p)` next to a module-level const failed
  the build, and `Table.Cell = function ...` is a component now.
- A page whose default export is `@runtime` (or `// @runtime`) rendered an empty region.
- The SSR renderer is supervised: after a crash every SSR/ISR page used to answer `200`
  with the empty build-time shell and ISR refresh stopped for good. It restarts, and pages
  answer `503` (`no-store`) while it is down. A region stream cut short is no longer a
  cacheable success. Sidecars no longer outlive a killed host.
- ISR caches evict the least recently used entry, background refresh re-renders only
  variants older than their window, and the first refresh waits one interval.
- A middleware or config rewrite to a page path without a trailing slash (`/feedback`)
  answered `301` and changed the URL; it is served in place.
- `node_modules/.bin/krate` was missing after `npm install @krate/core` on npm 10. The
  platform packages no longer declare `bin` (`check:release` enforces it); the fix reaches
  users with the next release of the platform packages. Until then `npx krate` works, as
  does `npm rebuild`. `@krate/core` no longer publishes a stray Linux compiler binary and
  the wrapper picks the platform package when installed from a registry; in
  `0.5.0-beta.1` a clean install failed on Linux with `spawn .../bin/krate EACCES`.
- `krate migrate nextjs` corrupted an `export default async function` page that has
  `generateMetadata` (it emitted `<async {...props} />`), and the generated metadata
  component was rejected by the renderer. A page that forwards `{...props}` lost its route
  params at build time, and an async `[slug]` page listed by `generateStaticParams`
  rendered with empty params.
- Build output and messages: a dev rebuild whose only page fails reports the failure
  instead of blaming `pagesDir`; `krate build` prints each failure once and keeps the
  diagnostic hint; esbuild's "the opening tag is here" note includes its position;
  `krate build ./typo` fails with "project directory ... does not exist" instead of
  creating the directory; `krate doctor` no longer calls an unset `output` a server build.
- Plugins could read and write outside the project through a symlink (`pluginapi`), and the
  MCP policy let `read_file` serve `.env` through a link or under another case (`.ENV`). The
  title of a page generated by a plugin route is escaped.
- A markdown autolink such as `<javascript:alert(1)>` was emitted as a link; it goes through
  the same scheme check as `[x](url)` and renders as text. The icon sanitizer also drops SMIL
  `set`/`animate` that target `href`, `<style>` that fetches external files, external
  `<image>`, `<iframe>`, `<object>` and `<embed>`.
- `<Image width={1000}>` (also 2000, 3000, 10000) failed with `KR8803`. Images are sized to
  what you ask for: `width={100}` ships 100w and 200w variants and `sizes="100px"` instead of
  six 640-2000w files. JPEGs with an EXIF orientation are rotated before resizing and GIFs
  work (animated ones are served as they are).
- Page-level and imported `.md`/`.mdx` ignored the `markdown` config; a list, quote or table
  directly inside a multi-line JSX element in MDX swallowed the closing tag. Frontmatter folds
  multi-line quoted strings, and a `+++` (TOML) or unterminated block warns. Hidden files such
  as editor lock files are skipped in collections. Short code blocks and tables no longer add
  a focus stop and a landmark each.
- `Tabs`, `Accordion` and other zero-JS components built from a `.map()` over a build-time
  array showed every panel and ignored `defaultValue`; the values are collected from the
  unrolled array. Islands from libraries written as `import React from "react"` (recharts,
  Headless UI) failed because the shared `preact/compat` chunk had no default export. Docs
  search snippets showed `&quot;` and `&#39;`.
- A tier decorator on a function or const wins over a same-named binding in the
  file (it used to leave an esbuild "Decorators are not valid here" error), and
  `@client export default <expression>` now explains how to name the component.
- An aliased import of a helper (`import { plain as pp } from "./x"` then
  `{pp()}`) rendered nothing and threw `pp is not defined` in the browser. The
  compiler no longer keeps path aliases in process-wide state, so builds of
  different projects in one process cannot see each other's tsconfig aliases.
- A code span that holds a longer backtick run (`` ` ```ts {1,3-5} ` ``) in
  an MDX page evaluated its `{1,3-5}` as an expression (it showed `-2`).
- The docs theme header put the GitHub and Twitter buttons edge to edge.
- An async page that sets `<title>` in `<Head>` served the title twice, and
  when the title's length differed from the baked one, the page body was spliced
  into the wrong place (inside a comment). Both the Go host and the portable
  handler are fixed; other `<Head>` children (`<meta>`) still render in place.
- A page that imports a module whose top-level code runs Redux Toolkit's
  `createSlice` or `configureStore` failed to build with "class declaration
  DraftMap inside a component or helper function" from immer. Library code under
  `node_modules` is no longer checked for client code generation.
- Attribute bindings and nested conditional tests in a hidden branch
  (`{user && <a href={user.url}>x</a>}`) no longer run while the branch is hidden.
- `import { default as logo }`, `import * as ns` (`ns.default`) and reads
  of an asset binding inside a class or parentheses did not resolve to the file's
  URL. An asset binding that stays unresolved, including one re-exported by a barrel
  module (`export { logo }`), now warns with KR7126 instead of failing silently
  in the browser.
- The Go host component render is cancelled with its request.
- An MDX parse error now points at the line and column of the offending tag
  or expression in the `.mdx` file instead of a position in generated code.
- A SPA navigation to a prefetched page dropped the link's `#fragment`
  (`<Link href="/docs/page#section">` landed at the top).
- `krate start` refused a site that has no root page (no top-level
  `index.html`) with "no build output found".
- A second `krate build` that replayed island pages from the disk cache wrote no
  island chunks and no Preact import map, so every island on a cached page was
  broken. The cache entry now carries the page's island entries.
- A `@server`, `@static` or `@runtime` component that uses `useState`, effects, class state or
  event handlers fails the build with `KR7110` (it used to build and ship a dead page),
  for `// @server`, `*.server.tsx`, decorators, config lists and class components.
- `useId()` in a child component no longer fails with `unresolved identifier
  __krate_useId`. Ids are unique per instance and the same in the static HTML and the
  hydration code, in children, lists (also rows added at runtime), conditional branches
  and layouts.
- `useEffectEvent` is lowered (it used to leave a bare call in client JS that threw).
- `<Activity>` and `<ViewTransition>` render their children instead of dropping them.
  `<SuspenseList>`, `cache`, `flushSync`, `useFormState`, the `react-dom` resource hints,
  `version` and `captureOwnerStack` no longer throw `x is not defined` in the browser or
  drop content.
- `@server` on `export default withX(Inner)` (and `memo(Inner)`) renders the component
  with the HOC applied, also when the HOC is declared in another module. A wrapper Krate
  cannot inline fails with `KR8030` instead of rendering nothing.
- Conflicting tiers fail with `KR7115`: `// @runtime` above `@server`, `Foo.server.tsx` with
  `@runtime`, a decorator against `serverComponents`/`runtimeDirs`, a `"@server"` body
  directive against a decorator. `@client` on one component of a `// @server` file still
  works. The rule is in Component Tiers.
- Imported components are classified against the file that declares them, and relative
  `serverDirs`/`runtimeDirs` entries match project-relative paths (they never matched).
- Custom elements no longer render `data="[object Object]"`: objects, arrays and functions
  are omitted from the HTML and set as properties on the client; `true` renders an empty
  attribute.

### Security

- A matcher-less `middleware` no longer skips URLs that merely end in a static extension.
  `/api/files/report.pdf` used to reach the API route without middleware; only a real static
  file skips it (Go host and portable handler).
- The canonical-slash redirect starts with `./`, so a last path segment like
  `ftp:3232235777` cannot redirect off-site.
- The Node, Bun and Deno API sidecar only answers the Krate host (it checks a per-process
  secret), so its loopback port cannot be used to skip middleware, CSRF and body limits.
- With `server.trustProxy`, the client address is the `X-Forwarded-For` entry
  `server.trustedProxies` hops (default 1) from the right, not the leftmost entry a client
  controls.
- The portable handler (Node target, Vercel, Netlify, Cloudflare) signs the flash cookie
  with HMAC-SHA256 through Web Crypto and never reads an unsigned or forged one. The key is
  `KRATE_FLASH_SECRET` (shared by every instance); without it the Node target uses a
  random per-process key and the serverless targets carry no flash state and log a
  warning. Go and TypeScript use one format, pinned by a shared test vector.
- Vercel, Netlify and Cloudflare follow `server.trustProxy` (it used to be hard-coded on
  for Vercel and Netlify). Not set means what each platform guarantees (Vercel's
  `x-forwarded-host`/`-proto`/`x-real-ip`, Netlify's `x-nf-client-connection-ip`,
  Cloudflare's `cf-connecting-ip`, the request URL elsewhere), `true` adds the forwarded
  headers of a proxy of yours, `false` trusts none; `x-forwarded-for`, `x-real-ip` and
  `forwarded` a client wrote never reach middleware or API routes. See Deployment.
- A Go region render is never served to another visitor: the cache key covers every value
  the component read of the request, or the whole request (headers like `Referer` and
  `X-Forwarded-For` included) when its reads cannot be recorded.
- The no-JS flash cookie is HMAC-signed, action cookies are `Secure` over https and
  whenever `SameSite=None`, CORS responses carry `Vary: Origin` for disallowed origins too,
  request paths are escaped in logs, request headers are capped at 64 KiB, and the Go API
  socket directory must be private to the user.

## 0.5.0-beta.1 (2026-11-04)

### Breaking

- tsconfig `paths` resolve exactly like `tsc`: targets are relative to `baseUrl`. The 0.4
  template (`"baseUrl": "./src"` with `"@/*": ["./src/*"]`) fails with `cannot resolve import
  "@/..."`; set `"baseUrl": "."`. A broken tsconfig is reported, and `extends` is followed.
- Tailwind output follows v4: oklch palette and the v4 font stack, renamed scale
  (`shadow-sm` is the old `shadow`, `shadow-xs` the old `shadow-sm`, likewise `blur`,
  `rounded`), `ring` is 1px `currentcolor`, `outline-none` removes the outline, and Preflight is
  the v4 one, on by default since alpha.1 (`tailwind.preflight: false` opts out). Output is layered
  (`@layer theme, base, components, utilities`): unlayered CSS beats Tailwind utilities, so
  a global reset such as `* { margin: 0; padding: 0 }` must move into `@layer base { ... }` or it
  overrides `p-*`/`m-*`.
- `krate dev` binds `127.0.0.1` (new `devServer.host`; `krate serve` still binds all interfaces).
- `krate start` only serves an existing `dist/`; `krate serve` builds and serves.
- Server-only output moved under `dist/.krate/`, including `manifest.json` (was
  `dist/manifest.json`). Static serving no longer lists directories or serves dotfiles.
- Unresolved imports, content schema errors and `<Image>` problems (`KR8801`..`KR8804`) fail
  the build with located errors; config values of the wrong type fail with the key and the
  expected type, and unknown keys warn.
- The production hydration runtime ships a core plus feature bundles; a build includes only the
  features its pages reference.

### Added

- Markdown renders with goldmark, with real MDX (ESM, inline JSX, expressions) and GFM alerts.
- A real CSS pipeline: `@import` with layers and cycles, CSS modules (keyframes, `composes`,
  `:global`), per-page CSS output, `@theme` and CSS-first Tailwind directives, `@apply`
  anywhere, container queries, and a candidate extractor for the whole file.
- `KRATE_PUBLIC_*` and `import.meta.env` constants are inlined and unexposed reads warn
  (`KR8310`); JSON, `?raw` and `?url` imports inline as constants; `KR8302` flags imported
  values that hydration code cannot see; `KR8810` flags collections shipped to the browser.
- No-JS server action posts carry state back in a flash cookie; `useActionState` keeps its
  state on redirect.
- Hydration source maps point at the `.tsx` handlers; the dev server reloads config and env,
  watches new directories and `public/`, and shows an error shell.
- Components: keyboard-operable overlays, ARIA roles, AA contrast, logical RTL properties,
  controlled overlays, `toast()`, higher-order components and store factories.
- SEO, `basePath`, fonts and search hotkey options; spec-shaped Web APIs in the embedded
  API/middleware runtime; Node `exports` semantics in the resolver.

### Fixed

- Several runtime fixes: update-depth errors reach the error boundary, effects re-track
  dependencies and report loops, `createMemo` is pull-based, `twMerge` groups derive from the
  utility. Tailwind candidates with apostrophes, regexes and template literals are found.
- Windows spawn in the npm wrapper and scaffolders, and a binary version check.
- Static serving: an open redirect and path handling were hardened.

## 0.5.0-alpha.4 (2026-10-28)

### Added

- Next.js migration (`krate migrate nextjs`) maps App Router routing, server components,
  client boundaries, cache/revalidation, and framework features.
- `@krate/runtime/cache` with `revalidatePath`, `revalidateTag` and `unstable_cache`, Next-style
  `revalidate`/`dynamic` segment exports, and an authenticated on-demand revalidation host.
- React islands: compiled React packages run as Preact islands, with React SSR.
- MCP server overhaul (M2-M5), the Simple docs theme, and the new SVG logo.

### Fixed

- Server, MCP, migration and runtime hardening, including ISR safety.

## 0.5.0-alpha.3 (2026-10-23)

### Added

- Server actions, with React 19 action hooks on the same transport.
- React parity: Suspense, `lazy`, `use()` and transitions, class lifecycles and error
  boundaries, keyed lists, React 18/19 events, forms and refs; a browser differential suite
  against React 19.
- Stable diagnostic codes (`KRxxxx`) with a registry, and a typed build-time interpreter for
  compile-time evaluation.
- A rewritten lexer and parser for ES2024 and JSX with source positions.

### Fixed

- Sidecar port collisions between concurrent servers, and a cluster bind retry on Windows.
- Minifier whitespace and comment handling; module-level `let`/`var` shared across components.

## 0.5.0-alpha.2 (2026-10-21)

- `tsx` is gone: `generateStaticParams`, API routes and the SSR renderer are bundled to
  JavaScript and run on plain Node.
- A lite router and a smaller runtime bundle.
- React compatibility R1 complete.

## 0.5.0-alpha.1 (2026-10-20)

- Precompressed assets (`--precompress`, gzip and brotli), router prefetch and reconcile
  batching, i18n, a config schema (`krate config --schema`) with unknown-key warnings.
- Faster builds: esbuild context reuse, image processing cache, a cached file resolver, an
  expression evaluation VM pool, CPU and heap profile flags.
- Tailwind Preflight on by default; no dev serve cache; MCP overhaul; React compatibility R1 beta.

## 0.4.0 (2026-10-16)

- Persistent build cache, CSS dead-code elimination and de-duplication, `krate inspect --json`,
  profiling, and a parallel page pipeline.
- `krate.config.ts` is evaluated in-process (esbuild plus QuickJS) instead of through `tsx`.
- Go runtime and server components with a unified Go API, a Bun API sidecar and Unix sockets
  for Go API routes, API timeouts and panic protection.
- CSS signals and CSS-only components, legacy browser support, and a docs theme with versioning,
  i18n and customisable search.
