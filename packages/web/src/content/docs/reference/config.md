---
title: Config Reference
order: 4
description: Every krate.config.ts key, with types and defaults.
---

# Config Reference

The complete `krate.config.ts` surface, type-checked with `defineConfig`.

## Build

```typescript
entry: "src/index.tsx",       // Entry point (default: src/index.tsx)
outDir: "dist",               // Build output directory (default: dist); `krate dev` uses .krate/dev-out
pagesDir: "src/pages",        // Pages directory (default: src/pages)
publicDir: "public",          // Static assets directory (default: public)
spa: true,                    // Client-side router (default: true; false omits it)
```

Set `spa: false` to use normal full-page navigation and omit the SPA router,
prefetch, and history code from the shared runtime. `navigate()` still works and
performs a full navigation.

The shared runtime chunk is built per site in production builds: the core
(signals, DOM bindings, events) plus the router, and only those optional pieces
(list rendering, class helpers such as `cn`/`twMerge`, server action forms,
error boundaries and class components) that the site's pages reference. The
chunk is bundled from the runtime's ES modules, so within those pieces only the
functions the site's code calls (and what they use) ship, and only those are
defined on `window`. The router API (`krateRouter`, `navigate()`) is always
defined. A counter page ships about 22 KB of gzipped JS (about
10 KB with `spa: false`); each extra piece adds between 1 and 5 KB gzipped.
`krate dev` always serves the full runtime.

The SPA router is not in the runtime chunk when the build can see all of the
site's client code. It is a chunk of its own (`chunks/router.<hash>.js`, about
11 KB gzipped) that the runtime loads once the page has settled, or at the
first pointer, touch, key or focus event, whichever comes first. The page
hydrates without waiting for it, which takes about half of the JS off the
path to an interactive page. Until the router has loaded, a link click is a
normal page load and `krateRouter.push()` and `navigate()` do the same; calls
that need the router (`krateRouter.prefetch()`, `subscribe`, a revalidation)
wait for it. A page with a client island, HTML rendered per request, or client
code the build cannot read keeps the router in the runtime chunk. Because the
router is a second file, a site downloads a little more in total (about 2 KB
gzipped) in exchange for the shorter path.

Only code and markup count as a reference: a call in client code, or a
server action form in the HTML. A heading, a code sample or any other text
that names an API (`requestFormReset`, `Children`, `"use server"`) does not, so
the runtime chunk, and its hash, change only when client code does. A page
with a client island or HTML rendered per request, or client code that reads a
computed global (`window[name]`) or calls `import()`, gets every piece with
every export defined. Same-origin scripts a page loads from `public/`
(`<script src="/app.js">` or `<Script src="/app.js" />`) are read the same way;
external URLs are not.

Code the build cannot see at all, such as a script injected at run time or a
third-party script that calls Krate globals, fails in production with
`ReferenceError: krateX is not defined` (or `... is not a function`) while
`krate dev` works. Ship the full runtime for such a site:

```ts
clientRuntime: { exports: "all" }   // default "auto"
```

## Site metadata

`site` is the canonical site metadata; `seo` is a deprecated alias (a config
using both gets a warning and `site` wins per field). The sitemap/feed/llms/robots
plugins inherit these values.

```typescript
site: {
  url: "https://example.com",   // where the site lives; a path here is the base path
  name: "My Site",
  description: "Default meta description",
  image: "https://example.com/og.png",
  titleTemplate: "%s | My Site",
  twitter: "mysite",            // twitter:site handle (@ optional)
  themeColor: "#0b1020",
  locale: "en",                 // <html lang> + og:locale
  icon: "/favicon.svg",         // <link rel="icon"> on pages that set no icon
  htmlAttributes: { class: "dark" },       // attributes of every page's <html>
  bodyAttributes: { class: "font-sans" },  // attributes of every page's <body>
},
```

A page without a `<title>` gets one from `name` (shaped by `titleTemplate`), the
same fallback `og:title` uses. A page with no head content at all and no `name`
gets `<title>Krate App</title>`; export `metadata.title` from the root layout or
set `name` to use your own. (`krate migrate nextjs` notes this when the root
layout sets no title: Next.js emits no `<title>` there.) `icon` is optional: without it no icon link is
emitted, and browsers find a `public/favicon.ico` on their own.

`htmlAttributes` and `bodyAttributes` take strings, numbers and booleans (`true`
writes a bare attribute, `false` and `null` drop it). Values are escaped. A page or
a layout can add to them or replace single attributes with `<html>` and `<body>`
elements inside `<Head>`; see [Document attributes](/docs/features/built-in-components/#document-attributes).

`defineConfig` also accepts a function invoked with the build context, and
`--mode <name>` selects the mode (and `.env.<mode>` files):

```typescript
export default defineConfig(({ command, mode, isDev }) => ({
  site: { url: isDev ? "http://localhost:3000" : "https://example.com" },
}));
```

Config files may be `krate.config.ts`, `.js`, `.mjs`, or `.json`. A `.json`
config cannot call the factory helpers (`docs()`, `defineContent`); write the
equivalent plain objects, or use a `.ts`/`.js` file.

`titleTemplate` applies only to bare page titles; a title that already carries a
site/section suffix (e.g. docs pages: `Guide - Site Docs`) is left unchanged so
the suffix is not duplicated.

Builds write a JSON Schema to `.krate/config.schema.json` for editor/tooling
completion (it is a local build artifact, not served with the site). A `.json`
config can reference it with `"$schema": "./.krate/config.schema.json"`.

## Minification

```typescript
minify: true,                 // Enable all minification (default: true)
minifyHTML: false,            // HTML minification (inherits minify); text keeps its white space inside <pre> and where CSS sets white-space to pre, pre-wrap, pre-line or break-spaces
minifyCSS: false,             // CSS minification (inherits minify)
minifyJS: false,              // JS minification (inherits minify)
```

Minification only controls whitespace/size optimizations. **Duplicate
declarations within a rule (including same-name CSS custom properties) are
always folded to the last value**, whether or not minification is enabled -
formatting is preserved when it is off.

## CSS

Page CSS is split by source into hashed files that pages share (a theme or a component's
stylesheet is one file for every page that uses it), `@import`s are inlined, and each
stylesheet is minified when `minifyCSS` (or `minify`) is on.
Tailwind generates CSS only for classes detected in the scanned sources, so
unused utility classes never ship. There are no per-feature CSS config toggles.

`@import` (and `url()`) may read `.css` files from the project root, from
packages in `node_modules` (including pnpm workspace links whose target is a
sibling package), and from the enclosing monorepo workspace root (the nearest
parent with `pnpm-workspace.yaml` or a `package.json` with `workspaces`). A
shared token file such as `@import "../../packages/tokens/tokens.css"` or
`@import "@acme/tokens/tokens.css"` therefore works in a monorepo. Anything
else is refused with a warning naming the resolved path; list extra
directories explicitly:

```typescript
cssImportRoots: ["../shared-styles"], // relative to the project root, or absolute
```

In `krate dev`, edits to such files outside the project root rebuild the pages
that import them (the file's directory is watched, not its subdirectories).

## Features

```typescript
sourcemap: false,             // Write per-page sourcemaps (index.<hash>.js.map)
sharedChunks: true,           // Hydrate imported components from shared chunks (default: true)
```

With `sharedChunks` on, the hydration code of a client component the page
imports (a layout, a theme or library component, anything outside the page
module) is compiled once into a content-hashed chunk under `chunks/c/` that
every page using it loads, and the page script keeps only a call per instance
with that instance's ids and data. Moving between pages then downloads only the
new page's small script. Components defined in the page module stay in the
page script, and so does the code of an imported component only one page uses
(in sourcemap builds it gets a chunk of its own). Dev builds and pages rendered
at request time keep every component in the page script. Set it to `false` to
put every component's code in the page script.

`krate dev` writes source maps for page scripts whether `sourcemap` is set or
not (with project-relative sources), so the dev overlay shows runtime errors at
their `.tsx` line; `sourcemap` decides only what `krate build` writes.

React syntax is always transpiled to Krate signals and effects; no config is
required.

## Precompression

```typescript
compress: {                   // on by default for production builds
  brotli: true,               // write .br siblings (default true; false turns them off)
  gzip: true,                 // write .gz siblings (default true; false turns them off)
}
```

Precompression runs on every production build, so a project with no `compress`
setting ships both encodings. Set `brotli: false` or `gzip: false` to skip one,
or both to skip precompression. `krate dev` never precompresses, and Krate Native
builds skip it. Brotli runs at level 11 for scripts and stylesheets and level 10
for HTML and other text (about 8% smaller than level 6); a sibling that is newer than its
source is kept, so only changed files are compressed again.

Build-time precompression writes `.br`/`.gz` siblings beside compressible assets
(HTML, CSS, JS, JSON, SVG, XML, ...). `krate serve` negotiates them per request
by `Accept-Encoding` (brotli > gzip > raw) and always sends
`Vary: Accept-Encoding`, falling back to on-the-fly gzip for dynamic responses. Siblings are used only
by the static file handler, after middleware, redirects and the SSR/ISR
decision, so they never bypass them and are never used for the HTML of a
request-time page. Range requests are answered uncompressed.
Static hosts such as Cloudflare Pages and Netlify serve the siblings
automatically. Assets under 1 KB, already-compressed formats (images, fonts,
wasm), and internal `.krate/` build artifacts are skipped.

## Head & scripts

```typescript
head: {
  meta: [{ name: "theme-color", content: "#0b1020" }],
  links: [{ rel: "preconnect", href: "https://cdn.example" }],
  scripts: [
    { src: "/analytics.js", defer: true },
    // { content: "/* inline */", module: true },
  ],
  // raw: ['<meta ...>'],
},
// concise raw form:
// head: ['<link rel="preconnect" href="https://cdn.example">'],
```

`head` injects into every page's `<head>` before CSP hashing. `scripts` supports
`src`/`content`, `async`/`defer`, `type`/`module`, and `attrs`. Use it for
analytics, fonts, and other site-wide tags.

## Response headers & security

> These apply to **`krate serve`** only. Static hosts (Netlify, Cloudflare,
> Vercel) ignore them; configure headers there instead.

`headers` applies custom response headers; `security` overrides the defaults
(`"off"` disables a header). A rule's `source` uses the
[source syntax](#source-syntax) (`"/:path*"` matches every path) and takes
`has` and `missing`. Rules are applied when the response is written, so they
win over a header a handler set itself, such as the `Cache-Control` of a public
file or a page. The one exception is the immutable `Cache-Control` Krate gives
its own content-hashed assets. Several matching rules apply in order, and the
last value for a header wins (`Vary` values are added instead).

A rule's `headers` is an object, or Next.js' array of `{ key, value }` pairs, so
a list built by a helper can be used as it is. In the array form the order is
kept and, when a name repeats (in any case), the last value wins.

```typescript
headers: [
  { source: "/assets/*", headers: { "Cache-Control": "public, max-age=31536000, immutable" } },
  { source: "/:path*", headers: [{ key: "X-Frame-Options", value: "DENY" }] },
],
security: {
  frameOptions: "SAMEORIGIN",
  referrerPolicy: "strict-origin-when-cross-origin",
  permissionsPolicy: "camera=(), microphone=()",
  hsts: "max-age=31536000; includeSubDomains",
},
```

`krate deploy` writes explicit `headers` rules to `_headers` (Netlify /
Cloudflare Pages) and to `vercel.json` (Vercel). Only explicit rules are emitted;
`security` settings apply to the running server (`krate serve`, `krate dev` and
the Node server handler) and are not written to those files, so static-host
behavior is not changed implicitly.

## Auth

`auth` configures [authentication](/docs/features/authentication/) from
`@krate/auth`. It holds the parts that are data. Callbacks, the database
adapter and credentials logic stay in `defineAuth()`, and the code wins when
both set an option.

```typescript
auth: {
  providers: [{ id: "github" }, { id: "okta", name: "Company SSO" }],
  session: { strategy: "jwt", maxAge: 60 * 60 * 24 * 7 },
  pages: { signIn: "/login" },
  adapter: { dialect: "sqlite" },
  twoFactor: { enabled: true, issuer: "My App" },
  passkeys: { enabled: true, rpName: "My App" },
  protect: [{ source: "/dashboard" }, { source: "/admin", roles: ["admin"], status: 404 }],
},
```

| Key | Type | Default |
|-----|------|---------|
| `enabled` | `boolean` | on when anything is configured |
| `basePath` | `string` | `"/api/auth"` |
| `trustHost` | `boolean` | `false` |
| `debug` | `boolean` | `false` |
| `providers` | `{ id, type?, name?, enabled?, options? }[]` | `[]` |
| `session` | `{ strategy, maxAge, updateAge }` | `jwt`, 30 days, 1 day |
| `pages` | `{ signIn, signOut, error, verifyRequest, newUser, twoFactor }` | built-in pages |
| `cookies` | `{ prefix, secure, sameSite, domain }` | `krate-auth`, secure on https, `lax` |
| `adapter` | `{ dialect, tables }` | none |
| `twoFactor` | `{ enabled, required, issuer, digits, period, algorithm, window, backupCodes }` | off |
| `passkeys` | `{ enabled, allowSignUp, rpName, rpId, origins, userVerification, residentKey, attestation, timeout, algorithms }` | off |
| `protect` | `{ source, roles?, redirect?, status? }[]` | `[]` |
| `rateLimit` | `{ enabled, max, window }` | 20 per 60 seconds |
| `redirects` | `{ signedIn, signedOut, allowed }` | none |
| `linking` | `{ automatic }` | `false` |

Provider options may not contain secrets (`clientSecret`, `secret`,
`password`, `apiKey`, `privateKey`, `token`): the build fails and points to the
`AUTH_<PROVIDER>_SECRET` environment variable instead. `session.strategy:
"database"`, `twoFactor.enabled` and `passkeys.enabled` require
`adapter.dialect`. An unknown provider id is a warning unless `type` is
`"oauth"` or `"oidc"`.

The cryptography providers (`crypto`), signed tokens (`tokens`) and sealing of
stored OAuth tokens (`accounts`) hold keys and functions, so they are options
of `defineAuth()` only. `passkeys.algorithms` is data and can be set here. See
[Cryptography providers](/docs/features/authentication/#cryptography-providers).

## Images

```typescript
images: {
  breakpoints: [640, 1080, 1920],
  quality: 80,
  sizes: "(max-width: 768px) 100vw, 50vw",
  placeholder: true,
  formats: ["webp", "original"],
  remotePatterns: [{ hostname: "images.example.com" }],
  // unoptimized: true,
},
```

Controls the `<Image>` pipeline: generated widths, encode quality, default
`sizes`, blur placeholder, output formats, and allowed remote hosts. A remote
`src` not listed in `remotePatterns` is a build error; `unoptimized` passes the
original image through.

`remotePatterns` hostnames support `*.example.com` (one label) and
`**.example.com` (any depth); `pathname` supports `*` (one segment) and `**`
(any depth), e.g. `"/images/**"`. A pattern may also set `protocol` (`"https"`
or `"http"`), `port` (a string; `""` matches only a URL with no port) and
`search` (the exact query string, with its `?`), checked as Next.js does: a field
that is not set allows anything. Output formats are WebP and the original
format; **AVIF is not supported** (it needs a separate encoder).

## Dev server

```typescript
devServer: {
  port: 3000,
  host: "127.0.0.1", // bind address (default loopback; "0.0.0.0" exposes the dev server on the network)
  open: true,
  overlay: true,   // open the error overlay on build, runtime and server errors (default true)
  toolbar: true,   // show the dev dock and its panel (default true)
  editor: "code",  // editor command for "open in editor" (default "code" = VS Code)
  proxy: { "/api": "http://localhost:8080" }, // forward matching paths during dev
  sourceLocations: false, // mark elements with their JSX source for visual editors (default false)
}
```

`sourceLocations` makes `krate dev` add `data-krate-src`, `data-krate-comp`
and `data-krate-dyn` to the rendered elements (also on with
`KRATE_DEV_SOURCE_LOCATIONS=1`); production builds never carry them. See
[Dev Source Locations](/docs/features/source-locations/).

`krate dev` binds to loopback by default, and its `/__krate/*` endpoints only
accept requests whose `Host` and `Origin` are the dev server itself (this blocks
DNS-rebinding and cross-site calls to `/__krate/open`). Set `devServer.host`
(or `server.host`) to expose it, for example `"0.0.0.0"` to test on a phone; the
`Host` check is then relaxed to the configured address.

`port` is the dev server port and takes precedence over `server.port` in
`krate dev` (`krate serve` uses `server.port`, then `devServer.port`). If the
port is busy, dev moves to the next free one and says so; `serve` fails with a
hint instead, and so does `krate dev --port <n>`, since a port given on the
command line is not negotiable.

`editor` is the editor command (for example `"code"`, `"cursor"`, `"idea"`,
`"subl"`, `"vim"` or `"zed"`) and may include flags. Krate adds the right
line-number syntax for each (`-g file:line` for VS Code family editors,
`--line N file` for JetBrains IDEs, `file:line` for Sublime and Zed, `+N file`
for vim); an unknown editor is opened with the plain file path. It is used by the
overlay's **Open in editor** buttons, the component inspector and
`GET /__krate/open`. The overlay's Settings tab can pick another GUI editor found
on your `PATH` for that browser (VS Code, Cursor, Windsurf, VSCodium, Zed,
Sublime Text, the JetBrains IDEs, ...); `editor` stays the default.

With `overlay: false` errors do not open the overlay; the dock still counts them
and opens it on click. `toolbar: false` removes the dock, its panel, the command
menu and the component inspector; the overlay still opens on errors unless
`overlay` is off too. See [the dev overlay](/docs/guides/error-handling/#the-dev-overlay). `proxy` forwards matching
path prefixes to a backend only in dev (longest prefix wins), so you can run a
separate backend without CORS; see [Dev proxy](#dev-proxy). In development, the JavaScript generated for each
page is unminified (with component comments) so devtools are readable; the shared
`@krate/runtime` chunk is the prebuilt, already minified runtime in both modes.
Production output minifies the page scripts too.

### Dev proxy

`devServer.proxy` maps a path prefix to a backend's URL:

```typescript
devServer: {
  proxy: {
    "/api": "http://localhost:4000",      // /api/users -> http://localhost:4000/api/users
    "/files": "http://localhost:5000/v1", // /files/a   -> http://localhost:5000/v1/files/a
  },
}
```

- A prefix takes whole path segments (`/api` and `/api/users`, not `/apis`), and
  the longest one wins. `"/"` takes everything but Krate's own `/__krate/`
  endpoints and the health checks.
- The path is not rewritten. A path in the target goes in front of it.
- The backend sees the `Host` of the dev server (`localhost:3000`), the same as
  `changeOrigin: false` in Vite, with `X-Forwarded-Host`, `X-Forwarded-For` and
  `X-Forwarded-Proto` beside it. A hosted API that picks a site by `Host` needs a
  small [API route](/docs/features/api-routes/) that calls it instead.
- Request and response bodies, event streams and WebSockets pass through as they
  arrive. `server.maxBodySize` (1 MB by default) applies to uploads: a larger
  one is a `413`.
- When the backend is down the answer is a `502` that names the target, and the
  terminal shows the error.
- The proxy runs before middleware, redirects and API routes. `krate start` has no
  proxy: use `rewrites` or your web server there.

## Logs

```ts
logs: {
  enabled: true,      // save each run's console output (default false)
  dir: ".krate/logs", // relative to the project, must stay inside it
  keep: 20,           // log files to keep, oldest removed first (negative keeps all)
}
```

With `logs.enabled`, `krate dev`, `build`, `serve`, `start`, `check` and `deploy`
write everything they print to `<dir>/<timestamp>.log` (colors removed, the name
and each line stamped in UTC) and print the path when they finish. Add the directory to
`.gitignore`; the default `.krate/logs` is already inside `.krate`.

## Update notifier

```ts
updateNotifier: false, // default true
```

`krate dev`, `build`, `serve`, `start`, `check`, `deploy` and `doctor` print one
line on stderr when a newer krate version exists:

```
Update available: krate v0.5.0 -> v0.5.1. Run `krate upgrade` to update ...
```

A prerelease such as `0.7.0-alpha.3` hears about its own channel (`alpha`) and
about newer releases; a release only about `latest`.

The line comes from a cached lookup, so it never slows a command down. The cache
(`update-check.json` in your user cache directory) is refreshed from the npm
registry in the background at most once a day; a command that finishes first waits
up to half a second for the answer. Nothing is sent but the registry request.

The notifier is off when `updateNotifier` is `false`, when `CI` is set (for
example `CI=1`), when `KRATE_NO_UPDATE_NOTIFIER` or `NO_UPDATE_NOTIFIER` is set,
when stderr is not a terminal, with `--json`, and for development builds.

## Tailwind CSS

```typescript
tailwind: {
  enabled: false,
  scanDirs: ["src"],       // directories to scan (or use `content` globs)
  content: [],             // Tailwind-style content globs; wins over scanDirs
  preflight: true,         // emit the Tailwind base reset (default; see below; false to opt out)
  strict: false,           // warn about classes that produce no rule
  darkMode: "media",       // "media" | "class" | "selector"
  executeConfig: false,    // evaluate tailwind.config in-process (else static parse)
}
```

`preflight` is on by default, except that a stylesheet which selects Tailwind's
parts and leaves out the base reset (`@tailwind components; @tailwind utilities;`
without `@tailwind base`, or `tailwindcss/utilities` without `tailwindcss/preflight`)
gets no reset, as in Tailwind. Set `preflight` explicitly to force either way.

## Content Security Policy

```typescript
csp: {
  enabled: false,
  directive: "",              // custom CSP string (empty = auto-generate)
}
```

The generated policy hashes the final (minified) document: executable inline
`<script>` and `<style>` blocks (JSON data blocks such as the site config never
execute and are skipped), the inline speculation-rules script, and `style="..."`
attributes (allowed with `'unsafe-hashes'` plus one SHA-256 hash per distinct
value). Styles set at runtime through the CSSOM (`el.style.x = ...`) are not
affected by CSP. When a CSP meta tag is present the client router does not
inject its runtime speculation-rules script (it would be blocked) and uses its
JS link prefetching instead. A CSP sent as an HTTP header cannot be seen from
the page, so there the router removes the script as soon as the browser blocks it.

## Markdown

```typescript
markdown: {
  gfm: true,
  headingAnchors: true,
  admonitions: true,
  codeHighlight: true,
  codeTheme: { light: "github", dark: "krate-dark" }, // or one name for both modes
  math: false,          // render $...$ / $$...$$ with KaTeX (CDN, loaded only on pages with math)
  plugins: ["./md/transform.ts"], // AfterMarkdownParse HTML transforms
}
```

`codeTheme` picks the syntax colours. A plain string (`"monokai"`) is one theme
for both colour modes; `{ light, dark }` picks one per mode, and a missing side
keeps its default (`github`, `krate-dark`). Any chroma style name works, and an
unknown one warns (`KR7150`) and falls back to the default for that mode. The
stylesheet follows the page's mode - the system preference, or a `data-theme`
attribute on `<html>` - and the markup is the same in both modes, so switching
needs no JavaScript and no second copy of the HTML. It applies to the `Code`
component and to fenced blocks alike.

Code that changes in the browser or is only known per request is highlighted
after the build; `highlight: { languages: ["ts"] }` lists the languages to load when
`lang` is not a literal (see [Code Highlighting](/docs/guides/code-highlighting/)).

Beyond GFM (tables, task lists, strikethrough, autolinks), the renderer supports
definition lists, footnotes (`[^1]`), emoji shortcodes (`:rocket:`), and
component directives - `:::card`, `:::steps` (`::step`), `:::tabs` (`::tab`),
and `:::code-group`. The `Tabs`/`Steps`/`Card`/`Code` components are auto-imported
for the docs plugin; elsewhere `:::component Name` wraps arbitrary components.

`markdown.plugins` lists JS/TS modules (relative to the project root) whose
default export transforms rendered HTML. Author them with `defineMarkdownPlugin`:

```ts
// md/transform.ts
import { defineMarkdownPlugin } from "@krate/plugin";
export default defineMarkdownPlugin((html) => html.replaceAll("TODO", "DONE"));
```

Each runs on the `AfterMarkdownParse` hook (async transforms are awaited) and
applies to rendered Markdown for both `.md`/`.mdx` page files and docs-plugin
pages.

## Runtime

```typescript
runtime: "node",              // "node" | "bun" | "deno"
```

## SSR / Streaming

```typescript
ssr: {
  streaming: false,           // force all *static* pages to streaming SSR
  ssrRuntime: "node",         // sidecar runtime: "node" | "bun" | "deno"
  rendererPort: 0,            // renderer sidecar port (0 = default)
  timeout: 5000,              // max render time (ms)
  maxCacheSize: 512,          // ISR in-memory cache entries
  cacheMemory: 64,            // MB for the in-memory render and data caches, per process
  nodeHeapLimit: 0,           // MB V8 heap per Node process (0 = from the container limit, -1 = V8 default)
  middlewareRuntime: "quickjs",  // middleware.ts runtime
  apiRuntime: "quickjs",        // API route runtime: quickjs | node | bun | deno | scriptc (experimental)
  scriptcStrict: false,         // apiRuntime "scriptc": fail the build for a route scriptc cannot compile
  apiWorkers: 1,                // embedded QuickJS API worker pool (default 1)
  apiIsolation: false,          // true = fresh VM per request (no shared state; slower)
  nodeWorkers: 1,               // Node sidecar worker processes (cluster)
  rendererWorkers: 1,           // SSR renderer worker processes (cluster; default 1)
}
```

- **`ssrRuntime`** - which runtime launches the SSR sidecar that renders
  SSR/ISR/streaming regions. `"node"` (default) runs the staged renderer driver
  with plain `node`; `"bun"` runs it with `bun run`; `"deno"` runs it with
  `deno run --allow-net --allow-read --allow-env --allow-sys`.
- **`streaming`** - forces all *static* (SSG) pages into streaming mode.
  Explicit per-page `isr`/`ssr` config still wins.
- **`middlewareRuntime`** and **`apiRuntime`** (`"quickjs"` | `"node"` |
  `"bun"` | `"deno"`; `apiRuntime` also accepts `"scriptc"`, below) choose which runtime executes middleware and API routes.
  Unset (default) uses the embedded QuickJS runtime with no Node.js
  dependency, and serves an API route from the Node sidecar when it imports a
  Node built-in or uses a global the embedded runtime lacks (`Buffer`,
  `__dirname`, `process.cwd()`, ...) without a feature check. `"quickjs"` pins
  every route to the embedded runtime: such a use is then a `KR7160` build error
  (a route can still opt into Node with `export const runtime = "nodejs"`); `"node"`/`"deno"` use the Node `http` sidecar; **`"bun"` uses a
  Bun-native sidecar built on `Bun.serve`** (no Node http stack, no cluster
  shim) - the fastest JS/TS sidecar option. The build bundles each API route
  only for the runtime that serves it, so run `krate build` again after
  changing `apiRuntime`; `krate serve` warns when the build is for another one.
- **`apiRuntime: "scriptc"`** is experimental and production only. `krate build`
  compiles the TypeScript routes that [scriptc](https://scriptc.dev) accepts
  into one native executable (needs `scriptc` on `PATH`, which needs Node 24 or
  later, and `clang` or `zig`; a missing tool is
  [`KR7236`](/docs/reference/diagnostics/#kr7236)); `krate serve` runs it as a
  sidecar. A route scriptc rejects keeps running on the embedded runtime and
  is reported as [`KR7238`](/docs/reference/diagnostics/#kr7238); **`scriptcStrict`**
  makes that an error. `krate dev` runs every route on the embedded runtime. See
  [API routes](/docs/features/api-routes/#native-typescript-routes-with-scriptc-experimental).
- **`nodeWorkers`** forks that many Node worker processes (`cluster`) for the
  API sidecar when `apiRuntime` (or `middlewareRuntime`) is
  `node`/`bun`/`deno`. Default `1`: one process that serves requests itself,
  like `next start`. Each extra worker loads its own copy of the routes, their
  dependencies and their connection pools, so raise it only for CPU-bound
  routes. (Ignored by the Bun sidecar, which is single-process.)
- **`rendererWorkers`** forks that many Node worker processes (`cluster`) for the
  SSR renderer, so page/region rendering uses more than one CPU. Default `1`
  (single process). Region and ISR caches are per-worker, and ISR disk
  persistence is disabled while clustered. Irrelevant when all request-time
  regions render on the Go host (Go components).
- **`cacheMemory`** is the memory budget, in MB, of each process's in-memory
  caches (default `64`): rendered ISR pages get half, PPR regions and the data
  cache (`fetch` and `unstable_cache`) a quarter each. Least-recently-used
  entries are evicted to stay under it, alongside the `maxCacheSize` entry
  limit, and a single entry larger than its share is not cached. With a shared
  `cache` adapter (Redis) this only bounds the local fallback.
- **`nodeHeapLimit`** caps the V8 old-generation heap of each Node process the
  server starts (the SSR renderer and the API sidecar's workers), in MB. The
  default `0` derives it from the memory limit of the server's cgroup (cgroup
  v2 or v1: a container limit or a systemd `MemoryMax`, the strictest on the
  way from its own cgroup to the root):
  60% of the limit split between the Node processes, at least 256 MB, so V8
  collects garbage before the container is killed instead of sizing its heap
  from the host's memory. Without a container limit V8's default is kept. `-1`
  turns it off, and a `--max-old-space-size` in `NODE_OPTIONS` wins.
- **`apiWorkers`** sizes the embedded QuickJS API worker pool (default `1`).
  Workers are long-lived VMs that each load a route once and reuse it, so
  module state persists across requests (Node semantics) and a pool larger than
  one runs requests in parallel. The default is 1 because the embedded VM's
  allocator takes one process-wide lock, so extra VMs mostly add contention;
  raise it for handlers that wait on I/O or timers.
- **`apiRouteWorkers`** maps compiled filenames from `.krate/api-routes.json`
  to dedicated embedded pools of 1–4096 workers each. For example,
  `{ "events/[topic].js": 5 }` reserves a separate pool for all topic values.
  Workers start on demand and keep independent module state. Use this for
  endpoints waiting on timers or streams. A queued request can time out
  with HTTP 504 after its route budget expires. Client cancellation removes
  it from the queue. Development, isolation mode and sidecars ignore these
  pools.
- **`apiIsolation`** runs every API request in a fresh VM (no shared module
  state). Slower; dev uses it automatically so route edits are picked up.

Page-level rendering is opted into per page via
`export const config = { isr | ssr | streaming, revalidate }` - see
[Rendering](/docs/core-concepts/rendering/). SSR/ISR/streaming pages render in
the sidecar, which resolves only the page's dynamic regions against the baked
static shell; the embedded QuickJS runtime is used for middleware, API routes,
and community plugins.

## Shared cache

```typescript
cache: {
  adapter: "redis",                 // "memory" (default) | "redis" | a module path / package
  url: process.env.REDIS_URL,       // redis://[user:password@]host:6379/0, rediss:// for TLS
  urlEnv: "REDIS_URL",              // variable a deployed bundle reads the URL from
  prefix: "krate:",                 // key prefix, so apps can share one store
  timeoutMs: 250,                   // one cache call; slower counts as down
  ttlSeconds: 604800,               // how long ISR entries stay in the shared store
  options: {},                      // passed to a custom adapter
}
```

Moves the ISR page cache and the data cache out of process memory and makes
`revalidatePath` / `revalidateTag` reach every instance. See
[Sharing caches between instances](/docs/guides/caching-and-revalidation/#sharing-caches-between-instances).
`krate deploy` bundles the settings without `url`; the deployed server reads
`urlEnv` (or `KRATE_CACHE_URL`).

## Partial prerendering (PPR)

```typescript
ppr: true,              // cache dynamic regions on non-ISR pages
ppr: { revalidate: 60 } // ...with a custom window (seconds)
```

Dynamic regions (Suspense primaries + `@runtime` components) are already spliced
into the baked shell. PPR additionally caches each region independently with
stale-while-revalidate. Per-region directives win: add
`export const revalidate = 30` to a `*.runtime.tsx` component to give just that
region a 30-second window. Region caches are bounded, persisted with the ISR
cache, and invalidated per route.

:::warning
Region cache keys include the route, parameters, and query - **not cookies,
headers, or sessions**. Do not enable `ppr` for regions that render
per-user/per-session content, or one user's output can be served to another.
:::

## Prefetch

```typescript
prefetch: "intent", // "intent" (default) | "viewport"
```

Links are prefetched on hover and focus (after a short intent delay) and right
away on touch or pointer press, so a tap or a quick click finds the document
already on its way. A prefetch also warms the page's stylesheets and scripts.
`"viewport"` also prefetches links as they scroll near the viewport (at most 5
per page), which costs requests on link-heavy pages. A `<Link prefetch>` prop overrides the site default
(`prefetch={false}` never prefetches). No prefetching happens when the browser
reports Save-Data or a 2g connection.

## View Transitions

```typescript
viewTransitions: "auto", // "auto" (default) | "off" | true | false
```

View Transitions are **on by default**: a site that sets nothing gets the
behaviour below. Set `viewTransitions: "off"` (or `false`) to turn them off;
`"auto"` (or `true`) is the default, and the project templates spell it out so
the choice is visible in `krate.config.ts`.

When enabled, the SPA router wraps each navigation to another page in the
native View Transitions API (`document.startViewTransition`), and every page
emits the cross-document `@view-transition { navigation: auto }` rule so
full-page loads morph too. A `router.refresh()` (including the refresh after a
server action revalidates) and a navigation that only changes the query string
of the current page swap in place without a transition, so a search box that
updates the URL on each keystroke does not cross-fade. Mark persistent chrome
with `data-view-transition="name"` to morph it instead of cross-fading.
Reduced-motion preferences are respected. `krate migrate nextjs` writes
`viewTransitions: "off"` unless `next.config` turns on
`experimental.viewTransition`, as Next.js navigates without one.

With View Transitions off (or unsupported), nothing animates: the current page
stays fully visible and interactive until the next one is ready, then swaps in
one frame. Style the pending state with `html[data-krate-navigating]` (see
[Loading states](/docs/core-concepts/routing/#loading-states)).

Pages carry the router's settings in a JSON data block in `<head>`
(`<script type="application/json" id="__krate_cfg__">`), and only when a setting
differs from the defaults: a `basePath`, `viewTransitions: "off"`, `prefetch: "viewport"`, or `krate dev`.
A site on the defaults has no such block. The block is data, not code, so a strict
`script-src 'self'` policy needs no allowance for it. With View Transitions on,
the `@view-transition` rule is an inline `<style>` (a `style-src` policy needs
`csp.enabled` hashing or `'unsafe-inline'` for it, or turn View Transitions off).

## Trailing slash

```typescript
trailingSlash: "always", // "always" (default) | "never" | "ignore"
```

The URL form of pages, honoured the same way by `krate serve`/`krate start` and the
`node`, `vercel`, `netlify` and `cloudflare` targets:

- `"always"`: `/history` answers `301` to `/history/` (Next.js answers `308` for `trailingSlash: true`, for every method; Krate redirects `GET` and `HEAD` only, with a relative `Location`).
- `"never"`: `/history/` answers `308` to `/history` (the site root stays `/`).
- `"ignore"`: no redirect in either direction; both URLs serve the page. Set it when
  the platform or another layer owns canonicalization, or when you want to link
  both forms.

A URL that matches no page follows the same slash rule as pages (`/nope` goes to
`/nope/` with `"always"`, `/nope/` to `/nope` with `"never"`) and then answers `404`
with the site's 404 page, whatever the `Accept` header says.

With `"never"` the redirect works like Next's default: it is a `308` (method and
body are kept) to the root-relative slashless path with the query kept, it applies
to every path that ends in a slash (`/api/*` and files included, any method), and
it is answered before config `redirects` and middleware, so middleware only sees
the canonical URL. With `"always"` the `301` comes from the page handlers, after
middleware and rewrites, for `GET` and `HEAD`; files with an extension
(`/feed.xml`) and `/api/*` are not redirected. The not-found page's own URLs and
the internal `/__krate/*` paths are never redirected. The setting changes what the servers answer, not what the
build writes: canonical URLs, sitemap entries and generated links still use the
slash form, so with `"never"` they point at URLs that redirect (write your own
links and `seo` URLs without the slash). On the `cloudflare` target the generated
`wrangler.jsonc` sets `assets.html_handling` to match (`drop-trailing-slash` for
`"never"`; `"none"` plus `run_worker_first: true` for `"ignore"`, because then the
Worker serves the pages from the assets). `krate deploy --target vercel` writes
`trailingSlash` into `vercel.json` (`"always"` is `true`, `"never"` is `false`,
`"ignore"` leaves it unset); `deploy.options.trailingSlash` still overrides it. On
`vercel` and `netlify` the CDN serves prerendered pages before the function, so
their URL form follows the platform's own setting; the function applies the mode to
the pages it serves.

## Plugins

```typescript
import { sitemap, feed, docs, robots, llms } from "@krate/core";

plugins: [
  sitemap({ baseUrl: "https://example.com" }),
  feed({ baseUrl: "https://example.com", type: "all", count: 20 }),
  robots({ disallow: "/admin" }),
  llms({ title: "Krate Docs" }),
  docs({ contentDir: "src/content/docs", title: "Docs" }),
]
```

The `sitemap` plugin lists every statically generated page once, at the URL the
site is served from (with a trailing slash and the `basePath`), percent-encoded
and XML-escaped. It leaves out error pages, dynamic-route fallback templates
(`blog/[slug]`) and pages with `<meta name="robots" content="noindex">`. Pass
`exclude: ["/admin/*", "/private/"]` (`path.Match` patterns) to drop SSR or
private routes. Canonical URLs, `og:url`, hreflang links and the `robots.txt`
`Sitemap:` line use the same form, and the document `<title>` follows
`site.titleTemplate`. A layout and a page that both emit `<title>`, a meta
description or `og:image` produce a single tag: the page wins.

The `feed` plugin emits `feed.xml` (RSS), `atom.xml`, and `feed.json` from the
docs content and adds `<link rel="alternate">` discovery plus JSON-LD
structured data to docs pages. `robots` and `llms` are typed factories like the
others; their options override the top-level `robots`/site metadata. The docs
plugin also renders tag/category index pages
(`/docs/tags/<slug>/`, `/docs/categories/<slug>/`) and fills each page's
"last updated" date from git history (disable with `docs({ lastUpdated: false })`).

Docs layout options:

```typescript
docs({
  // Sidebar: "auto" (default), "none", an explicit tree, or a JSON file.
  sidebar: "auto",
  // sidebar: [{ title: "Guides", children: [{ title: "Intro", url: "/docs/guides" }] }],
  // sidebar: { from: "file", file: "sidebar.json" },

  toc: true,          // table of contents (default true)
  breadcrumbs: true,  // breadcrumbs (default true)
  pagination: true,   // prev/next links (default true)
  editLink: { pattern: "https://github.com/org/repo/edit/main/:path" },
  search: { placeholder: "Search the docs", hotkey: "/" },
  rootLayout: false,       // wrap docs pages in the app's root _layout (default false)
  defaultTheme: "system",  // "light" | "dark" | "system" when no choice is stored
  themeScript: true,       // the pre-paint colour-mode script (default true)
  pageMarkdown: true,      // write each page's Markdown as <page>/index.md (default true)
})
```

`editLinkBase` is deprecated; use `editLink.base` (base URL + source path) or
`editLink.pattern` (a URL template with `:path`). `search.hotkey` (e.g. `/` or
`mod+k`) focuses the search input, and `search.placeholder` sets its placeholder.

## Extends & presets

```typescript
extends: "./base.config.ts",
// extends: ["@acme/krate-preset", "./local.config.ts"],
```

Bases are merged underneath this config: objects deep-merge (this config wins),
and additive arrays (`plugins`, `redirects`, `rewrites`, `serverComponents`,
`runtimeComponents`, `serverDirs`, `runtimeDirs`, `cssImportRoots`, `hostFunctions`, `hostDirs`) concatenate. Duplicate
`plugins` are de-duped by name, with the extending config winning. Paths resolve
relative to the extending config, then to `node_modules` (package presets -
resolved via `package.json` `krate`, `exports`, `module`, or `main`). Cycles are
rejected.

## Deploy

```typescript
deploy: {
  target: "vercel",                  // netlify | vercel | cloudflare | gh-pages | node | docker
  options: { cleanUrls: "true", trailingSlash: "false" },
  worker: "src/cloudflare.ts",       // cloudflare: module merged into the Worker (default src/cloudflare.ts)
},
```

`krate deploy` uses this target unless `--target` is passed; the adapter options
customize the generated host files. The top-level [`trailingSlash`](#trailing-slash)
setting is mapped onto the host's own option where there is one.

`deploy.worker` is the module whose exports are merged into the generated
Cloudflare Worker: cron `scheduled`, `queue`, `email` handlers and Durable Object
classes. Without it, `src/cloudflare.ts` (or `.mts`, `.js`, `.mjs`) is used when it
exists; `deploy.worker: "none"` skips it. `deploy.cloudflare.cache: true` stores
cacheable SSR responses in `caches.default`. See
[Cloudflare Workers](/docs/guides/deployment/#cloudflare-workers).

## i18n & versions

```typescript
i18n: { defaultLocale: "en", locales: ["en", "fr"], localeLabels: { fr: "Français" } },
versions: { current: "v2", versions: ["v2", "v1"], labels: { v1: "1.x (legacy)" } },
```

`localeLabels` / `labels` override the built-in display names in the locale and
version switchers (docs plugin).

`i18n` and `versions` are **docs-scoped**. For app pages, use `[locale]` dynamic
routes + content collections (Krate does not auto-prefix arbitrary page routes).

Docs pages emit `<html lang>` for their locale server-side. Any page can override
it with `export const lang = "fr"` (or `export const config = { lang: "fr" }`).

## Redirects & rewrites

```typescript
redirects: [
  { source: "/old-page", destination: "/new-page", permanent: true },
  { source: "/moved", destination: "/new-home", statusCode: 308 },
  {
    source: "/store",
    has: [{ type: "query", key: "vehicle" }],
    destination: "/templates",
    statusCode: 308,
  },
],
rewrites: [
  { source: "/docs/:path*", destination: "/documentation/:path*" },
],
```

A rule has these keys:

| Key | Meaning |
|-----|---------|
| `source` | The path to match, see [Source syntax](#source-syntax). |
| `destination` | Where to send the visitor, or the internal path a rewrite serves. `:name` placeholders are filled from the match. |
| `permanent` | Redirects only. `true` answers 301, `false` (default) 302. |
| `statusCode` | Redirects only. One of 301, 302, 303, 307 or 308. Wins over `permanent`. A config migrated from Next.js uses 308 and 307, the statuses Next sends. |
| `has`, `missing` | Conditions on the request, see [has and missing](#has-and-missing). Redirects, rewrites and `headers` rules all take them. |
| `basePath` | Redirects only. `false` matches and redirects outside the [base path](#base-path). |

### Source syntax

`source` is the path-to-regexp 6 syntax Next.js uses, so a `next.config` rule
works unchanged:

| Form | Matches |
|------|---------|
| `/about` | exactly `/about` |
| `/blog/:slug` | one segment, bound to `:slug` |
| `/docs/:path*` | zero or more segments (`/docs`, `/docs/a/b`) |
| `/docs/:path+` | one or more segments |
| `/p/:id?` | an optional segment |
| `/files/:id(\d+)` | a segment that matches the regex |
| `/x/(\d+)` | an unnamed regex segment (it captures nothing you can use) |
| `/blog{/:slug}?` | an optional group |
| `/store/:slug((?!compare$)[^/]+)` | any segment except `compare` |
| `/legacy/*` | Krate's older form: the rest of the path is `:splat` |

Matching is case sensitive and, in `redirects`, `/x` does not match `/x/` for a plain
path. Rewrite sources and patterns with parameters also match a trailing slash.

Regexes run on Go's RE2 engine, which has no lookahead or lookbehind. One form
is supported: a negative lookahead at the start of a parameter's regex, as in
`:slug((?!compare$)[^/]+)`. Krate checks the parameter value against the
lookahead's alternatives (`$` means the end of the value). Any other pattern RE2
cannot run (lookbehind, a backreference, a lookahead elsewhere) is a config error
([KR8355](/docs/reference/diagnostics/#kr8355)) when the config loads, never a
rule that silently does nothing. Handle such a request in `middleware.ts`.

`headers` rules take the same syntax. A header source with no `:`, `(` or `{`
keeps its older meaning: an exact path, a trailing-`*` prefix (`/assets/*`) or a
`path.Match` glob.

### has and missing

```typescript
{
  source: "/app",
  has: [
    { type: "host", value: "(?<org>[a-z]+)\\.example\\.com" },
    { type: "header", key: "x-device", value: "ios|android" },
  ],
  missing: [{ type: "cookie", key: "session" }],
  destination: "/orgs/:org",
}
```

An item is `{ type, key?, value? }` with `type` one of `query`, `header`, `cookie`
or `host` (`host` takes no `key`; it is the host name without the port, lower
cased). The rule applies when every `has` item matches and no `missing` item
does.

- Without `value`, an item matches when the field is present and not empty, and
  its value is captured under the key's name (letters only, header names lower
  cased): `{ type: "query", key: "vehicle" }` makes `:vehicle` available in
  `destination`.
- With `value`, the field must match the regex as a whole (`^(?:value)$`).
  Named groups are captured, and a `host` item without groups captures `host`.
- A repeated query parameter is judged by its last value, and repeated headers
  are joined with `, `.
- `value` regexes run on RE2, with the limits above (KR8355).

### Query strings

A redirect carries the request's query string to the destination. Keys the
destination sets itself win: `/store/plans?x=1` with a rule to `/store` goes to
`/store?x=1`, and a destination `/search?src=old` keeps `src=old` whatever the
request sent. Values filled into a destination's query string are escaped so
they cannot add a parameter. A rewrite merges the destination's query into the
request's the same way.

### Order

For each request, `krate serve` and `krate start` apply:

1. `headers` rules, on every response (they also cover redirects and errors).
2. `redirects`, before middleware. A redirect applies to `/api/*` too, and a
   maintenance gate in middleware does not hide it.
3. Middleware.
4. `rewrites`, after middleware, so middleware sees the URL the visitor asked
   for.
5. Routes, pages and files.

The first redirect that matches answers. The same holds for the first matching
rewrite.

## SEO & robots

`seo` is retained for compatibility; prefer `site` (see [Site metadata](#site-metadata)),
which also supports `titleTemplate`, `twitter`, `themeColor`, and `locale`.

```typescript
seo: {
  baseUrl: "https://example.com",
  siteName: "Krate",
  description: "A modern static site generator",
  image: "https://example.com/og.png",
}
robots: {
  allow: "/",
  disallow: "/admin",
  sitemap: "https://example.com/sitemap.xml",
}
```

## Component tiers

```typescript
serverComponents: ["DataTable"],   // names -> @server
runtimeComponents: ["AuthCheck"],  // names -> @runtime
serverDirs: ["src/components/server"],
runtimeDirs: ["src/components/runtime"],
```

## React islands

```typescript
react: {
  islands: ["some-canvas-library"], // packages that must run on real React
},
```

- **`islands`** - npm packages that must run on real `react` and
  `react-dom`, not on Preact. A module that imports one becomes a
  client-rendered real-React island. Packages that depend on
  `react-reconciler`, `@react-three/fiber` or `react-konva` (`@react-three/drei`,
  `react-konva`, ...) are detected without being listed. See
  [Libraries built on a React reconciler](/docs/guides/react-compatibility/#libraries-built-on-a-react-reconciler-real-react-islands).

## Native (experimental)

```typescript
hostFunctions: ["addTask", "src/lib/db.ts"], // names or paths -> host code
hostDirs: ["src/host"],                      // every module -> host code
native: { appId: "com.acme.app", productName: "Acme" },
```

`hostFunctions`, `hostDirs` and the `native` block configure the desktop target.
See [Native](/docs/native/) and [Host code](/docs/native/host-code/).

## TypeScript path aliases

```typescript
pathAliases: {
  "@/*": ["./src/*"],
},
tsBaseDir: ".",
```

Path aliases are also read automatically from `tsconfig.json`
(`compilerOptions.paths` and `baseUrl`) - e.g. `@/components/Button` ->
`src/components/Button`.

## Content collections

```typescript
content: {
  blog: {
    dir: "src/content/blog",              // default: src/content/<name>
    schema: {
      title: "string",
      order: { type: "number", required: true },
      tags: "string[]",
      status: { type: "string", enum: ["draft", "published"], default: "draft" },
    },
  },
},
```

`content` may be a plain object or `defineContent({...})` (an optional identity
helper for editor assistance). Entries under each `dir` are validated against
the schema; violations fail the build. Types are generated into
`.krate/types/content.d.ts`. See
[Typed Routes & Content](/docs/features/typed-routes/).

## Output mode

```typescript
output: "static",   // default: request-time rendering allowed
```

`"static"` makes the build fully static: dynamic routes only render the params
returned by `generateStaticParams` (unknown params 404), and SSR/ISR/streaming
are disabled. Individual pages can re-enable dynamic params with
`export const dynamicParams = true`. See
[Static output & dynamic params](/docs/features/typed-routes/#static-output--dynamic-params).

## Browser compatibility

```typescript
compat: {
  mode: "modern",     // "modern" (default) | "legacy" | "hybrid"
  userAgent: false,   // hybrid only: emit a UA-selectable legacy document
},
```

Controls how CSS Signals are emitted for browser support (see
[Browser Support](/docs/core-concepts/browser-support/)):

- **`modern`** (default) - `:has()` selectors, zero client JS for CSS-signal
  pages. Requires `:has()` (Chrome/Edge 105+, Safari 15.4+, Firefox 121+).
- **`legacy`** - emits class-based selectors plus a tiny scoped shim instead of
  `:has()`, so interactive CSS-signal pages work on browsers without it.
- **`hybrid`** - emits both, each wrapped in `@supports selector(:has(*))`, and
  feature-gates the shim. Modern browsers keep the zero-JS `:has()` path; legacy
  browsers get the shim. One document, no server involvement.

`userAgent: true` (hybrid only) additionally writes per-page sibling documents
(`index.modern.html` and `index.legacy.html`), each linking a **variant-only**
stylesheet (modern-only / legacy-only). `krate serve` sends the matching sibling
to User-Agent-classified visitors, preferring Chromium's `Sec-CH-UA` client hint
(requested via `Accept-CH`) over the `User-Agent` string, and sets
`Vary: User-Agent, Sec-CH-UA`. The default
document stays the full hybrid, so static hosts (which cannot select per
request) still serve a document that works everywhere.

## Quality checks

```typescript
checks: {
  a11y: "error",                  // "error" | "warning" | "off" | boolean
  seo: "warning",
  perf: "warning",
  rules: { "perf/js-budget": "error" },
  ignore: ["seo/og"],
  budget: {                       // per-route budgets, KB
    js: 150,                      // hydration + shared runtime
    hydration: 50,                // route hydration bundle
    islandJS: 100,                // island chunks
    route: 350,                   // HTML + CSS + JS + islands
  },
  failOn: "error",
  custom: ["./checks/my-rule.ts"],
},
```

`failOn` accepts only `"error"` or `"warning"`; any other value is a config
error (checked when the config loads, for every command).

When a `checks` object is present, `krate build` runs the quality gates and
fails on findings at or above `failOn`. `krate check` runs the same rules
against the emitted output. Alongside the a11y/SEO/perf rules, Krate checks
`seo/broken-link` (internal links resolve to a known route),
`a11y/broken-anchor` (in-page `#id` targets exist), `seo/og-image` (absolute
Open Graph image), and `seo/duplicate-meta` (unique titles/descriptions across
pages). See [Quality Checks](/docs/features/quality-checks/).

## Dead-code elimination (DCE)

```typescript
dce: {
  css: true,          // prune unused CSS-module rules (default true)
  js: true,           // JS dead-code elimination (default true)
  aggressive: false,  // EXPERIMENTAL: also drop local helpers the scan can't prove unused
},
```

CSS DCE removes `.module.css` rules whose scoped class never appears in the
page's HTML (global, Tailwind, and component styles are never touched). JS DCE
is conservative by default. Disable both with `--no-dce`.

:::warning
**Experimental:** `dce.aggressive` additionally drops local helper functions the
reference scan cannot prove are used. This can remove a function that is only
referenced from a part of the component body the scan does not inspect, so it is
off by default and may change behavior. Leave it off unless you have verified the
output; use `--no-dce` to disable DCE entirely.
:::

## Fonts

```typescript
fonts: {
  preload: true,      // <link rel="preload"> for @font-face fonts (default true)
  display: "swap",    // default font-display injected when a face omits it ("off" to skip)
  preloadLimit: 4,    // most fonts preloaded per page
},
```

Preloading covers every stylesheet (global and page-imported). Each
`@font-face` contributes its first `woff2` source (woff/ttf fallbacks are never
preloaded unless they are the only source); relative `url()`s resolve against the
stylesheet, not the page. Faces for non-Latin `unicode-range` subsets are
skipped, and a `/* no-preload */` comment inside an `@font-face` block opts that
face out.

Each page preloads only the fonts it can use on first render. Sans (body) faces are
preloaded on every page; a monospace face is preloaded only when the page's HTML
contains a `<pre>` or `<code>` element. A face counts as monospace when its family
name contains `mono`, `code`, `courier`, `consolas` or `menlo`, or when it is listed
in a `font-family` stack or custom property (such as `--font-mono`) that includes
the `monospace` keyword. Code that only appears after client rendering does not
count, so such a page loads its monospace font on demand. A face whose file the
site does not serve (for example `url('/fonts/x.woff2')` with no `public/fonts/x.woff2`)
is not preloaded, and the build prints one warning per URL. Reference fonts with a
relative `url()` to have the build copy and content-hash them.

## Go (components & API routes)

:::warning Deprecated
Go components (`go.componentDirs`) are deprecated as of Krate 0.6.0 and will be removed in a future release. Use TSX Server Components instead. Go API routes (`go.apiDirs`) remain supported.
:::

```typescript
go: {
  enabled: true,                          // default true
  module: "krate-goapi",                  // module path when none is provided
  deps: [{ path: "github.com/x/y", version: "v1.2.3" }],
  replaces: [{ from: "example.com/x", to: "../local/x" }],
  exclude: [{ path: "github.com/a/b", version: "v9.9.9" }],
  tidy: false,                            // run `go mod tidy` before building
  componentDirs: ["src/components"],      // scanned for *.go components
  apiDirs: ["src/api"],                   // Go API routes (first dir is used)
  apiEnabled: true,                       // build Go API routes
},
```

`go` configures the unified Go host that compiles **Go API routes**
(`src/api/**/*.go`) and **Go components** (`componentDirs/**/*.go`, see
[Go Components](/docs/features/go-components/)) into one binary. It supersedes
the older `goApi` block (deprecated; its values are folded into `go`, and a
config that sets it gets a warning).

Go is **enabled by default** with `componentDirs: ["src/components"]` and
`apiDirs: ["src/api"]`, so no config is needed for the default layout. Run
`krate go:init` once to set up editor intellisense (a project `go.mod` +
`go.work`, the vendored helpers under `.krate/goext`, and `.krate/types` in your
`tsconfig.json`). Go requires the Go toolchain at build time.

Source trees are preserved: helper files keep their package, and each route file
compiles into its own generated package. A `src/api/go.mod` or
`src/components/go.mod` is used verbatim; otherwise a project-root `go.mod` is
merged (its `require`/`replace`/`exclude` directives are copied and relative
`replace` paths rebased), falling back to a generated module. The helper
packages (`krate`, `runtime`) are vendored under `.krate/goext` and imported via
their real paths (`github.com/kratejs/krate/packages/compiler/goext/...`). See
[API routes](/docs/features/api-routes/).

## Base path

Set where the site lives in `site.url`. A path there is the base path, so this
is all a site under a sub-path needs:

```typescript
site: { url: "https://example.com/example/a" },  // served under /example/a
```

`basePath` sets the path directly and wins over `site.url`. Use it when the URL
path and the serving path differ, for example behind a proxy that strips the
prefix (`basePath: "/"` forces the root):

```typescript
basePath: "/docs",   // serve the whole site under a sub-path (default: path of site.url)
```

With a base path, the build prefixes:

- hydration scripts, runtime chunks, stylesheets, dynamic `import()` chunks
  (see [import()](/docs/guides/react-compatibility/#suspense-lazy-use-and-transitions))
  and workers;
- imported assets, `<Image>` output, and generated URLs in CSS;
- `url(/x.png)` in CSS and `<link>` and `<script>` URLs in `<head>`, when the
  file exists in `public/`. Other root-relative URLs may belong to another app
  on the host, so they stay as written;
- `<Link href>`, `navigate()`, `krateRouter` and `redirect()` in the browser,
  and root-relative links and images in Markdown (pages and the `html` of
  content collection entries);
- canonical URLs, sitemaps, feeds and `llms.txt`.

Write every one of these as a path from the site root, without the base path:
`<Link href="/about">`. Relative, `#hash`, `?query` and absolute URLs are never
changed.

Plain `<a href="/about">` and `<img src="/logo.png">` stay exactly as written, so
they point outside the site. A literal value gives a
[`KR7144`](/docs/reference/diagnostics/#kr7144) build warning: use `<Link>`, or
`<Image>` or an import. A value computed at run time gets no warning.

### Linking to the rest of the domain

When Krate is one app of several on a domain (the marketing site at `/`, Krate
at `/app`), links to the other apps must not get the base path. Use the
explicit opt-out:

```tsx
<Link href="/pricing" basePath={false}>Pricing</Link>
<a href="/blog" data-krate-no-base>Blog</a>
<a href="https://example.com/pricing">Absolute URLs also work</a>
```

`basePath={false}` and `data-krate-no-base` use the URL as written, never
rewrite it (at build time, in server renders and in the browser), and keep the
click out of the client router, so it is a normal full-page navigation. They
also silence `KR7144`. `<Link external>` is different: it only skips client
navigation and still adds the base path, for in-site pages that must load
normally. Config `redirects` use `basePath: false` the same way.

`krate serve` and `krate dev` mount the site under the base path, and requests
outside it are redirected in. Code behind the base path sees paths without it, and
a root-relative `Location` it answers with gets the prefix on the way out. Config
`redirects` work the same way unless a rule sets `basePath: false`; see
[Redirects & Rewrites](/docs/features/redirects-rewrites/#under-a-base-path). Static hosts serve `dist/` as uploaded, so mount
it at the same path. See [Deployment](/docs/guides/deployment/#sub-paths-and-custom-domains).

## Server

```typescript
server: {
  host: "",             // bind address for `krate serve` (default: all interfaces, for containers)
  port: 3000,           // falls back to devServer.port, then 3000
  maxBodySize: 1048576, // request body cap in bytes (0 = defaults)
  trustProxy: false,    // honor X-Forwarded-Proto/Host/For from a reverse proxy
  trustedProxies: 1,    // reverse proxies in front of Krate (with trustProxy)
  shutdownTimeout: 15,  // seconds in-flight requests get to finish on SIGTERM
},
```

The port comes from `--port`, then the `KRATE_SERVE_PORT` and `PORT`
environment variables (serve/start only), then `server.port` (or
`devServer.port`); `--host` overrides `server.host` the same way
(`KRATE_SERVE_HOST` for serve/start). Request bodies are capped
(1 MiB for pages/middleware, 25 MiB for API routes by default). `GET /healthz`
is a liveness probe; `GET /readyz` is readiness (fails while an expected SSR
sidecar is down). Both stay reachable at the root even under a `basePath`.

By default the server ignores client-supplied `X-Forwarded-*` headers and
replaces them with what it observed, so handlers cannot be spoofed. Behind a
trusted reverse proxy set `trustProxy: true`: request URLs seen by middleware
and API routes use `X-Forwarded-Proto` / `X-Forwarded-Host`, the server-action
CSRF origin check compares against the forwarded host, and the client address is
the `X-Forwarded-For` entry `trustedProxies` hops from the right (default 1: the
address your proxy saw). Entries a client puts at the front of the header never
count. Set `trustedProxies` to the number of proxies in front of Krate if there
is more than one (a CDN and a load balancer, for example).

On the Vercel, Netlify and Cloudflare targets `trustProxy` has a third state: not
set means "what the platform guarantees", `true` adds the forwarded headers of a
proxy of yours, `false` trusts none. See
[Proxy trust on the serverless targets](/docs/guides/deployment/#proxy-trust-on-the-serverless-targets).

On `SIGINT`/`SIGTERM`/`SIGHUP` the server stops accepting connections, lets in-flight
requests finish for `shutdownTimeout` seconds (default 15), then stops its
sidecars and exits with status 0. A second signal (more than half a second
after the first) exits immediately.

## Server packages, traced files and env directory

```typescript
serverExternalPackages: ["sharp", "@napi-rs/canvas"],  // stay in node_modules at run time
outputFileTracingIncludes: {                           // extra files for the node deploy output
  "*": ["assets/fonts/**", "workers/image.js"],
  "/api/og": ["node_modules/@resvg/resvg-js-*/**"],
},
outputFileTracingRoot: "../..",                        // monorepo root: mirror it in the node deploy output
envDir: "../..",                                       // where .env files are read from
envPrefix: ["KRATE_PUBLIC_", "NEXT_PUBLIC_"],          // names inlined into client code (default ["KRATE_PUBLIC_"])
```

- `serverExternalPackages` lists npm packages that server bundles do not
  bundle: API routes compiled for the embedded runtime (a route that imports one
  becomes Node-only and runs on the Node sidecar) and the `node` deploy bundle,
  which imports them from a `node_modules` it writes next to `server.mjs`.
  A package that contains a native `.node` addon is detected and handled the
  same way without being listed. Entries are package names, not paths. The
  platform deploy targets (Vercel, Netlify, Cloudflare) bundle everything and
  refuse a native addon with an error that names the package. See
  [Self-hosting](/docs/guides/self-hosting/).
- `outputFileTracingIncludes` maps a route key (kept for compatibility with
  Next.js, any key works) to globs of project files that `krate deploy --target
  node` copies next to `server.mjs` at their project-relative paths, and that
  `--target docker` carries into the image. Globs are relative to the project
  root (`*`, `?`, `[a-z]` and `**` are supported), may not be absolute, and may
  contain `..` only when `outputFileTracingRoot` is set. Files are checked against
  the project root (or the tracing root) when they are copied. Use it
  for files that import tracing cannot see: a worker entry loaded by path, a
  platform binary chosen by a computed `require`.
- `outputFileTracingRoot` is the directory the `node` deploy output mirrors,
  usually a monorepo root. A relative path resolves against the project root;
  the directory must contain the project. With it, `server.mjs` is written to
  `dist/.krate/server/<project below the root>/server.mjs`, included files go to
  `dist/.krate/server/<path below the root>` (their globs may leave the project
  but not the root), traced packages go to `dist/.krate/server/node_modules`,
  and the server starts in its own directory, like Next's standalone output.
  Unset (the default), the output is flat. See
  [Self-hosting](/docs/guides/self-hosting/#monorepo-layout-outputfiletracingroot).
- `envDir` is the directory the `.env`, `.env.<mode>`, `.env.local` and
  `.env.<mode>.local` files are read from. A relative path resolves against the
  project root and may point at a parent directory, such as a monorepo root; it
  must exist. It applies to `krate dev`, `build`, `serve`, `start` and `deploy`,
  to `krate.config.ts` itself (the config is evaluated again with the variables
  from `envDir`) and to everything that reads `process.env` at build or serve
  time. Only variables whose names start with a prefix in `envPrefix`
  (`KRATE_PUBLIC_` by default) are inlined into client code.
  Changes to files in `envDir` outside the project are not watched by `krate
  dev`; restart it.
- `envPrefix` is a string or a list of strings: the name prefixes of the
  environment variables that are inlined into client code and statically
  rendered output (default `["KRATE_PUBLIC_"]`). Each prefix must end in `_`;
  an empty prefix is an error because it would expose every variable. List
  `"NEXT_PUBLIC_"` next to the default to keep the names of a migrated Next.js
  app. Only add prefixes whose variables are safe to ship to the browser.

## CORS

```typescript
cors: {
  enabled: false,                       // default: same-origin only
  origins: ["https://app.example"],     // ["*"] when omitted
  methods: ["GET", "POST"],
  headers: ["Content-Type"],
  credentials: false,
  maxAge: 600,
},
```

Preflight `OPTIONS` requests are answered automatically when enabled.

## API sidecar

Forward `/api/*` to your own HTTP service. Requests are forwarded first, and a
`404` falls through to Krate's built-in Go/TS/QuickJS routes, so the sidecar can
own exactly the routes it wants (including dynamic segments like
`/users/[id]`) with no route declarations.

```typescript
api: {
  sidecar: {
    // Supervised: Krate launches and stops the process.
    command: "node", args: ["server.js"], port: 8080,
    // ...or proxy-only for an already-running service:
    // target: "http://127.0.0.1:8080",
    prefix: "/api",   // path prefix the sidecar owns (default "/api")
  },
},
```

See [API Routes](/docs/features/api-routes/#custom-api-sidecar).

## Tailwind `@apply`

Plain utility `@apply` is expanded in your CSS (`p-4`, `font-bold`, ...).
Variant (`hover:*`, `md:*`) and descendant-selector (`space-x-*`) utilities
become nested rules inside the rule that applies them (native CSS nesting).
Unknown utilities are reported as build warnings and left unexpanded.

## Validation

```typescript
validate: (config) => { /* optional build-time validation */ }
```

### Config load errors

`--config <path>` selects a different config file. It resolves against the
project directory and must exist: a mistyped path is an error naming the path,
not a silent fallback to the defaults. Without `--config`, Krate looks for
`krate.config.ts`, `.js`, `.mjs` or `.json` and uses the defaults when none is
present.

A config that does not parse fails the command with `file:line:col`, the
offending source line and a hint - for example stray text after
`export default { ... }`, an unclosed brace, or invalid JSON in
`krate.config.json`. The same applies to a base pulled in with `extends`.

Configs are normally evaluated in the embedded JavaScript runtime, so imports,
TypeScript syntax and `extends` all work. If that runtime cannot run a
module-free config, Krate falls back to a static reader for a plain
`export default { ... }` literal and prints a warning saying so; `extends` is
ignored on that path. The static reader applies the same type rules as the
evaluated path: a wrongly typed nested value (for example `server.port: "80"`)
is an error, not silently skipped.
