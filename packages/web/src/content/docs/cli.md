---
title: CLI Reference
description: Reference for every krate CLI command.
order: 4
---

# CLI Reference

The `krate` CLI is the single entry point for building and serving Krate sites.

| Command | Description |
|---------|-------------|
| `krate build [dir]` | Production build |
| `krate dev [dir]` | Build + dev server (port 3000) + hot reload; restarts on config/env changes |
| `krate serve [dir]` | Build + HTTP server (production preview); `--no-build` serves the existing output |
| `krate start [dir]` | Serve the existing build output without rebuilding (production start) |
| `krate init [dir]` | Scaffold a new project (alias: `create`; via the npm wrapper) |
| `krate types [dir]` | Generate route/content TypeScript declarations only |
| `krate typecheck [dir]` | Generate types, then run `tsc --noEmit` without its errors about tier decorators |
| `krate go:init [dir]` | Set up `go.mod`/`go.work` + vendored helpers for Go intellisense |
| `krate verify [dir] [/route...]` | Verify responsive layouts with project Playwright |
| `krate check [dir]` | Build and run quality gates (a11y/SEO/perf); non-zero on failure |
| `krate fix [dir]` | Apply conservative, parse-gated source fixes (dry-run unless `--apply`) |
| `krate migrate [dir] --offline --json` | Inspect a Vue + Vite app or plan a Next.js migration |
| `krate migrate nextjs [dir]` | Plan or apply a conservative Next.js migration |
| `krate inspect [dir]` | Build and print the compiled site model (`--json`) |
| `krate deploy [dir]` | Build, then write host adapter files (`--target`, `--static-only`) |
| `krate clean [dir]` | Remove build output and the compiler cache |
| `krate doctor [dir]` | Print a diagnostic summary of the project and toolchain |
| `krate upgrade [version]` | Upgrade the project's `@krate/*` packages to the latest or a given version (`--global`, `--dry-run`) |
| `krate info [dir]` | Print a paste-ready environment report for bug reports (`--json`) |
| `krate explain <code>` | Print the cause, the fix and a docs link for a diagnostic code |
| `krate config [dir]` | Print the fully resolved configuration (`--schema` for the JSON Schema) |
| `krate plugin add <pkg>` | Install a JavaScript or TypeScript plugin and print the config that registers it |
| `krate mcp [dir]` | Start the MCP (Model Context Protocol) server (stdio, or `--http`) |
| `krate native` | [Desktop apps](/docs/native/) with a system webview and host code |
| `krate version` | Print the version |
| `krate help [command]` | Print usage; `krate <command> --help` prints one command's usage |

Flags that apply to more than one command: `--config <path>` (an explicit path
that does not exist fails the command with an error naming the path, rather than
falling back to the defaults; with no `--config`, a project without a config file
uses the defaults), `--out-dir <path>`,
`--mode <name>` (environment mode, like `KRATE_ENV`; selects `.env.<name>` and is
passed to a function-form `defineConfig`), `--verbose`, `--precompress`,
`--sourcemap`, `--no-dce`, `--simple` (plain output), `--json`, and `--apply` (for `fix` and `migrate`).

## `krate init`

Scaffolds a new project from `create-krate-app`. The command lives in the
`@krate/core` npm wrapper (not the native binary) so it works on every platform
and delegates to the same release channel as the running core package.

```sh
krate init my-app
krate create my-app            # alias
krate init my-app --template krate
npx create-krate-app@latest my-app
```

| Flag | Description |
|------|-------------|
| `-t`, `--template <react\|krate\|dashboard>` | Starter template: `react` (default) uses React idioms and typechecks out of the box; `krate` uses signals and native `class`; `dashboard` is an [app with sign-in](#the-dashboard-starter) |
| `--tailwind` / `--no-tailwind` | Set up [Tailwind CSS](/docs/core-concepts/styling/#tailwind-css) with a theme and base styles, or plain CSS (the default) |
| `--with <add-ons>` | [Add-ons](#add-ons), separated by commas: `auth`, `drizzle`, `vitest` (default: none) |
| `--ci` | Add `.github/workflows/ci.yml`: install, typecheck, test (with `vitest`), build and `krate check` |
| `-y`, `--yes` | Ask nothing: take the default of every option not given |
| `--use-npm` / `--use-pnpm` / `--use-yarn` / `--use-bun` | Choose the package manager |
| `--skip-install` (`--no-install`) | Skip dependency installation |
| `--no-git` | Do not create a git repository |

The scaffolder needs Node.js 20 or later and says so before it creates anything.

In a terminal the command asks for what you did not pass. Without a terminal, in
CI (`CI` is set) and with `--yes` it takes the defaults.

The folder may already hold what a new repository has: `.git`, `README*`,
`LICENSE*`, `.gitignore`, `.gitattributes`, `.github`, `.vscode`, `.idea` and
`.DS_Store`. Your README is kept and the missing lines are added to your
`.gitignore`. When any other file would be overwritten, or the folder holds
anything else, the CLI names it and changes nothing. Use `.` for the current
folder.

A new project gets a git repository with a first commit, unless the folder
already is inside a repository or a worktree: then nothing is created or
committed. When the first commit fails (git has no name and email, or a hook
refuses it), the project is still complete and the CLI prints what to run.

For a documentation site, use `create-krate-docs` instead.

### The dashboard starter

`--template dashboard` is a small app to start an internal tool or a product's back
office from: sign-in, a sidebar, an overview with figures and a chart, a table with
search, sorting and pages, forms checked on the server, deleting with undo, and a
light and dark theme. It is written like the `react` starter, with
[`@krate/components`](/docs/reference/component-library/) and
[`@krate/auth`](/docs/features/authentication/).

```sh
npx create-krate-app@latest my-app --template dashboard
```

It runs without any service. The scaffolder makes a password and a secret for this
project and writes them to `.env`, which git ignores; sign in with `ADMIN_EMAIL` and
`ADMIN_PASSWORD` from there. Customers are kept in a JSON file. `--with drizzle` keeps
them in a database instead: run `npm run db:push`, then put the sample customers in
from Settings. The project's README says how to add sign-in providers and deploy.

### Add-ons

```sh
npx create-krate-app@latest my-app --with auth,drizzle   # a new project
cd existing-app && npx create-krate-app@latest add vitest # an existing one
```

| Add-on | What it adds |
| --- | --- |
| `auth` | Sign-in with [`@krate/auth`](/docs/features/authentication/): `src/auth.ts` with the GitHub provider, its API route, and `/account`, a page rendered on the server that shows who is signed in |
| `drizzle` | A SQLite database (a local file, or Turso) with [Drizzle](https://orm.drizzle.team): `src/db`, an example table and `/api/notes`, `drizzle.config.ts` and `db:*` scripts |
| `vitest` | `vitest.config.ts`, an example test, and the `test` and `test:watch` scripts |

They combine: with both `auth` and `drizzle`, users and sessions are kept in the
database. A new project also gets the variables in `.env.example` and a `.env`
with a random `AUTH_SECRET`.

`add` works in the folder of an existing Krate project. It writes new files and
adds missing dependencies and scripts to `package.json`, then installs with the
package manager of your lockfile. It never overwrites a file: one that exists is
left alone, and what is left to do is printed (the add-on's version of that file,
variables for `.env`, lines for `.gitignore`).

`krate init add vitest` runs the same command, at the version of your project.

## `krate build`

Builds the site into `outDir` (default `dist`). Use a dedicated output
directory. Krate stages files before publication and checks whether the
existing output belongs to a Krate build. It preserves unrelated files
such as `CNAME` in a previous build.

```sh
krate build
krate build ./my-site
```

| Flag | Description |
|------|-------------|
| `--config <path>` | Path to a config file (default `krate.config.ts`). Relative paths resolve against the project directory; a path that does not exist is an error |
| `--out-dir <path>` | Override the output directory |
| `--watch` | Build again when files change, the ones of linked workspace packages included. A change of the config, `.env` or `package.json` is read first. After the first build a failure is printed and the last good output stays |
| `--verbose` | Print diagnostic detail during the build (e.g. reactive validation warnings) |
| `--profile` | Print where the build spends its time (see below) and disk-cache hits/misses |
| `--sourcemap` | Emit source maps for generated JS (also disables the build cache) |
| `--no-dce` | Disable CSS/JS dead-code elimination |
| `--precompress` | Write `.br` + `.gz` siblings for compressible assets even if `compress` turns them off (both are on by default) |
| `--table` | Print the size of each route and its change since the last build |
| `--simple` | Plain output, without the progress tree |
| `--mode <name>` | Set the environment mode (like `KRATE_ENV`); loads `.env.<name>` and is passed to a function-form `defineConfig` |
| `--keep-going` | Publish successful pages even if others fail. The command still exits with an error. |
| `--replace-out-dir` | Allow replacement of an output directory that Krate did not create. Back up files you need first. |

With `--profile`, Krate reports stage timings, cache reuse and output changes.
Builds stage files under `.krate/` before publishing them.

While it runs, a terminal shows what is being worked on, with counts where the
amount is known. The tree goes away when the build ends:

```text
  [212/318] build
  ├─ pages [96/143]
  │  ├─ /docs/cli/
  │  └─ /docs/features/api-routes/
  ├─ client bundle
  └─ images [12/40]
     └─ hero.png 1280w
```

`krate deploy`, `check`, `serve` and `inspect` show it too. There is no tree with
`--simple`, in CI, when the output goes to a file or another program, or on a
terminal that cannot redraw lines (`TERM=dumb`, an old Windows console, fewer than
40 columns or 8 rows). Colours are off when the output is not a terminal, and with
`NO_COLOR`; `FORCE_COLOR=1` keeps them in a pipe. Without a UTF-8 locale the
branches are drawn with ASCII characters.

Warnings are printed before that line, and so is what exceeds a budget of
[`checks.budget`](/docs/reference/config/). The first 25 budget warnings are
listed; `krate check` shows all.

`krate build --table` also prints one row per built page, the 25 heaviest first:
its mode, and the gzipped size of the HTML and of the scripts and stylesheets it
loads. A `vs last` column shows how each route's total changed since the previous
build (`new` for a route that was not there). The lines below it name the routes
that are gone and the change in everything shipped, with shared files counted
once. Every build keeps its sizes in `.krate/build-summary.json`, so the previous
build does not need to have printed them; `krate clean --all` removes the file.
Sites with more than 20,000 pages are not compared.

During the build the compiler:

1. Runs plugin `BeforeBuild` hooks (the docs plugin generates pages here).
2. Builds every page in parallel (SSR evaluation + hydration codegen).
3. Merges CSS, inlines `@import`s, folds duplicate declarations (always), and runs minification when enabled.
4. Writes hashed JS chunks, the shared runtime chunk, and `.krate/manifest.json`.
5. Copies `publicDir` assets, compiles API routes, middleware, and runtime components.

A file the build cannot write (a full disk, an unwritable `outDir`) fails the
build with a non-zero exit and an error naming the path, rather than leaving
HTML that links a stylesheet or script that does not exist.

## Build caching

Krate stores compiled pages, modules and bundles in `.krate/cache/build/`.
The index records the inputs each entry used. The compiler checks file contents,
the runtime, configuration and lockfile before reusing work. A page that reads
one article can survive an edit to another article in the same collection.

Use `krate build --profile` to check reuse. Run `krate clean --cache` after
editing an installed dependency in place, or set `KRATE_NO_BUILD_CACHE=1` to
skip the build cache. Protect cached output as you would your server bundles.

For large static sites without scripts, islands or server routes, set
`KRATE_STATIC_BATCH_SIZE` to a positive page count. Batching disables the
build and compression caches.

### Change report

After each production build, `krate build` writes `dist/.krate/changes.json`,
which lists the output files that were added, changed or removed since the
previous build of the same project and `outDir`:

```json
{
  "version": 1,
  "baseline": false,
  "outDir": "dist",
  "added": [],
  "changed": ["dist/legal/privacy/index.html", "dist/.krate/server-bundles/legal/privacy.server.mjs"],
  "removed": [],
  "unchanged": 4830,
  "startupChanged": true,
  "startupFiles": ["dist/.krate/server-bundles/legal/privacy.server.mjs"],
  "restartRequired": true
}
```

Paths are relative to the project root. `baseline` is `true` when there was no
previous build to compare with; every file is then listed as added.
`startupFiles` are the changed files that server code loads once at startup:
everything under `dist/.krate` (manifests, route tables, server and API
bundles) and the server files under the project's `.krate` (actions,
middleware, instrumentation, API route tables, the Go API host).

`restartRequired` is `true` whenever anything changed. `krate start` indexes
every output file when it starts and keeps small files in memory once served,
so swapping files under a running server is not reliable, static files
included: a new file is not found, and a replaced one can still be served from
memory or with its old size until the server restarts. A deploy can skip the
restart only when nothing changed.

## `krate dev`

Starts the development server with hot reload. Pages build on first request.
Use `--eager` to build them all before serving or `--warm` to build unvisited
pages in the background while idle. With `--port 0`, Krate chooses a free
port and prints the URL. This also works for `serve` and `start`.

```sh
krate dev
krate dev --open                # open the browser once the server is up
krate dev --host 0.0.0.0        # listen on the network and print a LAN URL
krate dev --host 0.0.0.0 --qr   # ...and a QR code a phone can scan
krate dev --simple              # plain lines, no keys
krate dev --port 4000           # fails with an error if 4000 is busy
```

- Writes and serves its output from `.krate/dev-out`, not `outDir`, so `krate build`
  (or a `pnpm verify` that builds) can run while the dev server is up without
  replacing the chunks the dev pages import. `krate build`, `start`, `serve` and
  the deploy adapters keep using `outDir`; a dev edit never touches it. `--out-dir`
  on `krate dev` still picks the directory explicitly.
- Prints the network URL when the server listens beyond loopback; with `--qr`, in
  a terminal, also a QR code for it so a phone on the same network can scan it.
  `--open` (or
  `devServer.open`) opens the browser once; a restart does not open another tab.
- In a terminal single keys work while it runs: `o` opens the browser, `r`
  restarts the server (reloading the config), `c` clears the screen, `q` quits and
  `?` lists them. Ctrl+C works as always. There are no keys in CI, with
  `--simple`, for a job in the background, or when the input is not a terminal;
  `--repl` then reads a letter followed by Enter.
- Each thing that happens is a line with the local time: a page built on request,
  an edit with the number of pages it concerns and what the browser did
  (reloaded, styles swapped, text patched), a compile of the Go or Rust API
  routes, a restart and what caused it. In a
  terminal the same event again changes its line and counts, as in `×5`:

  ```text
    14:02:11  ✓ /                          ssg                        22 ms
    14:02:40  ↻ src/components/Nav.tsx     12 pages, reloaded         38 ms
    14:02:52  ↻ src/pages/global.css       1 page, styles swapped      9 ms  ×5
    14:03:20  ⟳ krate.config.ts            server restarted          120 ms
    14:05:02  ✓ /pricing fixed                                        18 ms
    14:06:31  ↻ Rust API                   restarted, 2 routes         1.4 s
  ```

  A page that failed builds again with every edit, open in a tab or not, and says
  `fixed` when it works. While its error stays the same the line reads
  `still failing` and the error is not printed again.

  What your own code prints is shown as it is, between these lines. `--simple`,
  pipes and CI get a line for every event. `.krate/dev.log` has a format of its
  own for tools.
- Serves the site on port 3000 (configurable via `devServer.port`, which wins
  over `server.port` in dev), bound to `127.0.0.1` only. Use `devServer.host` to
  expose it on the network. If that port is taken and you did not pass `--port`,
  the next free one is used and the terminal says which. With `--port <n>` a
  busy port is an error and nothing starts, as with `krate serve`. The sidecars
  (API, Go API, renderer) listen on loopback ports the OS picks, not on ports
  next to the dev server's, so dev servers on neighbouring ports do not collide.
- Watches new, renamed, edited and deleted source files and directories.
  A collection edit runs validation again. Unchanged Markdown and eligible
  static pages can reuse their results from the previous build.
  Edits in `public/` are mirrored into the output immediately.
- Editing `krate.config.*`, `tailwind.config.*`, `tsconfig.json` or `.env*`
  reloads the settings and restarts the dev server in place (open tabs reload by
  themselves). A config that fails to load keeps the previous server running and
  shows the error in the overlay. The watcher checks for settings edited
  during the initial build and ignores delayed notifications for unchanged
  settings. You can start the server immediately after generating a project.
- Uses SSE hot reload to push updates to open tabs after a short (75 ms)
  debounce. Continuous writes trigger periodic builds. Stylesheet-only edits
  can swap the CSS without reloading the page.
- For small static page edits, Krate can update multiple text labels in
  place, including labels from a shared component. Adding or removing plain
  inline emphasis such as `<em>` or `<strong>` can also preserve local state.
  Krate checks the rendered document and the live text before applying
  the batch. Changed scripts, attributes, unsupported markup or mismatched
  text trigger the usual reload. Use matching CLI and runtime versions.
- During a rebuild, an anonymous static HTML probe may receive a previously
  completed page marked with `X-Krate-Dev-Snapshot: previous` and
  `Cache-Control: no-store`. Check for the saved content when measuring
  freshness. Browser navigations still wait for publication.
- Reconnecting tabs use the last event ID to catch up after a missed build.
  Browsers that expose navigation `Server-Timing` also catch edits between
  loading the HTML and opening the first event stream. Use the matching
  development runtime and CLI for this behavior.
- After a watcher error, Krate rechecks the project. It also checks collection
  files in batches to catch missed edits that preserve the file size and
  timestamp. A full scan can take several seconds on large sites.
- When the SSR renderer, a Node or Go API sidecar or the middleware fails, the
  overlay shows what failed with its stack (for middleware), its exit code and
  the last 40 console lines, with a button that restarts the sidecar, and names the file with the full output: `.krate/dev.log`, or
  the run log when [`logs`](/docs/reference/config/#logs) is enabled. A sidecar
  that is still down is shown again after a page reload, and the entry goes away
  once it restarts. The same entries are listed as `kind: "server"` errors in
  `/__krate/state`.
- Shows compilation errors inline via the dev error overlay. If the first build
  fails, the browser shows an error page with the overlay and recovers on the
  next successful build. Safe fixes can be applied from the overlay.
- Adds a dev dock to every page with the route, its render mode and the last
  rebuild, a panel (route details, component inspector, build activity, logs,
  settings) and a command menu (`Alt+K`) for routes and dev actions such as
  rebuilding a page, restarting the dev server or clearing the cache. See
  [the dev overlay](/docs/guides/error-handling/#the-dev-overlay).
- Writes `.krate/dev-server.json` (URL and pid, removed on exit) and mirrors the
  console output, one timestamped line per line, to `.krate/dev.log`. The
  [MCP server](/docs/features/mcp/) uses them, and the loopback-only
  `/__krate/state` endpoint, to report build and browser errors to agents.
- With `KRATE_DEV_SOURCE_LOCATIONS=1` (or `devServer.sourceLocations`), marks
  every element of the project's JSX with `data-krate-src="path:line:col"` for
  visual editors. See [Dev Source Locations](/docs/features/source-locations/).

## `krate serve`

Builds the site and serves the production output over HTTP.

```sh
krate serve
krate serve --no-build     # serve the existing dist/ without rebuilding
```

Useful for previewing `dist/` exactly as a static host would serve it.
`preview` is an alias.

## `krate start`

Serves an existing build without rebuilding - the command to run in a
container or on a server after `krate build`. It exits with an error and a hint
when there is no build output.

```sh
krate build
krate start
```

`krate start` reads the output once: it indexes every file when it starts and
keeps small files in memory once served. Restart it after copying a new build
into `outDir`; until then it serves the old files and does not find new ones
(see the [change report](#change-report) and its `restartRequired`).

### Port and host

`dev`, `serve` and `start` accept `--port <n>` and `--host <addr>`. For `serve`
and `start` the port is resolved as: `--port`, then `KRATE_SERVE_PORT`, then
`PORT`, then `server.port` / `devServer.port` (default 3000); `krate dev` uses
`--port` then the config. `KRATE_SERVE_HOST` sets the bind address the same
way. Port `0` takes any free port, which the terminal names, and `krate dev`
keeps it across restarts. An invalid value (`--port abc`, `PORT=70000`) is an
error. A busy port is an
error for `serve` and `start`, and for `krate dev --port <n>`; `krate dev` without
`--port` moves to the next free port and prints the one it chose. Internal
sidecars pick free ports automatically (in dev, never next to the server port).

On `SIGINT`/`SIGTERM`/`SIGHUP` the server drains in-flight requests (see
`server.shutdownTimeout`), stops its sidecars and exits with status 0. The npm
`krate` launcher forwards these signals to the native binary, so stopping the
launcher's pid (for example from a process manager) stops the server too.

## `krate check`

Builds the site and runs the compiler-enforced quality gates
(accessibility, SEO, performance) against the emitted HTML. Exits non-zero
when a finding meets the configured `checks.failOn` severity (default
`error`) - ideal for CI.

```sh
krate check
```

See [Quality Checks](/docs/features/quality-checks/) for configuration and the
built-in rule list.

## `krate verify`

Check a built page or a running local app at several screen sizes. Verify
measures real scrolling and any layout expectations you declare. It takes
no screenshots by default. It runs page scripts, so only use it on a project
you trust with test data.

Install Playwright 1.48 or later in the project and install a browser once.
Verify never downloads a browser, starts a dev server or rebuilds your site.

```sh
npm install -D playwright
npx playwright install chromium
krate build
krate verify
krate verify /pricing --viewport 360x800
krate verify /pricing --viewport 390x844 --viewport 768x1024 --json
krate verify --ci --from build
```

A route starts with `/`. Use `--dir packages/web` to select the project,
especially for an absolute directory. Without routes the sweep reads
concrete pages from the build manifest, including generated parameters.
An explicit route also works against a running server without a manifest.
Krate prefers a running local dev session outside CI. Use `--from dev` to
require it or `--port 3000` for a local request-time server. Static output
cannot exercise SSR, ISR or streaming. Redirects, missing contracts, failed
assets and unstable measurements can make a case incomplete. A soft error
page with no recognisable marker may still need a fixture readiness check.

| Exit | Meaning |
| --- | --- |
| 0 | All selected cases completed with no confirmed, unsuppressed defect |
| 1 | At least one confirmed defect |
| 2 | Invalid or incomplete run, even if some defects were confirmed |

For CI, build from the intended checkout first. Verify checks modification
times of common project inputs against the manifest. This is a freshness
check, not proof that external data or every dependency matches. Use
`--changed --base origin/dev` to select changed page files. The default base
is HEAD. Shared or unknown edits widen the sweep. Use `--watch` alongside a
running dev server or a separate build process. `--sample 10` picks a subset
by source and route length and cannot be used with `--ci`.

### Coverage and evidence

The default sweep starts at 320×740, 360×800, 390×844, 430×932, 768×1024,
1024×768, 1440×900 and 844×390. It adds up to twelve CSS boundary probes
and four nearby failure probes per route. Complex queries, inaccessible
stylesheets and ambiguous containers may remain unresolved. Explicit
`--viewport` values disable refinement. Only measured sizes and states
are covered. Split large projects into runs of at most 256 routes and
4,096 cases. A worker runs for at most five minutes.

Use `--profile dark`, `rtl`, `touch`, `large-text`, `long-text` or
`reduced-motion` for one additional condition. Long text repeats the
content of leaves marked `data-verify-long`. Set `--locale fr-FR` or
`--engine firefox` or `--engine webkit` to change the browser environment.
Chromium is the default. Each run launches one browser with up to two
fresh contexts at once. `--sequential` runs one at a time.

A root overflow requires both excess inline extent and scroll movement
over one CSS pixel on two independent navigations. A nested carousel can
scroll normally. `--strict` adds review observations for possible clipping
and covered controls. These observations never fail CI. The terminal shows
up to three distinct findings. `--json` returns the versioned report with
case recipes, geometry, incomplete cases, grouped instances, omitted routes
and counters. A page source identifies its route module. A locator identifies
the measured element. Neither establishes the line responsible for a style.

### Project expectations

Create `krate.verify.json` in the project root. This sidecar stays out of
the page. For example, require one element to be centred inside the content
box of its parent and describe how to open the mobile menu.

```json
{
  "contracts": [
    {
      "route": "/pricing",
      "state": "default",
      "assert": [
        {"check":"center","target":"#plans","relativeTo":"main","box":"content","axis":"inline","tolerancePx":2}
      ]
    }
  ],
  "states": {
    "menu": {
      "steps": [
        {"action":"click","target":"#menu-button"},
        {"action":"wait","target":"nav.open"}
      ]
    }
  }
}
```

Run `krate verify /pricing --state menu` to exercise that state. Contracts
apply only to their named state. Both selectors must identify one visible
box. The signed offset compares the target border box midpoint with the
reference midpoint on `inline`, `block`, `x` or `y`. The reference box can
be `content` or `border`. The default tolerance is one CSS pixel.

States accept up to twelve steps with CSS selectors. Use `click`, `focus`,
`scroll`, `wait` or `press` with a `key` such as `Enter` or `Escape`.
To test an unresolved dynamic pattern, add a `fixtures` array with entries
like `{"pattern":"/team/[id]/","route":"/team/demo/"}` and use a running
server. For intentional horizontal navigation add a `suppress` array with
the exact `route`, `check`, `target`, `owner` and `reason` and an optional
`expires` Unix timestamp in seconds. Review unused and expired entries.

### Visual review

```sh
krate verify /pricing --visual --viewport 390x844
krate verify /pricing --view crop --selector '#plans' --overlay
krate verify /pricing --view sheet --json
krate verify /pricing --view full --tile 1
```

The default visual view is a single viewport. Public captures go under
`.krate/` or into `pngBase64` with `--json`. A full view returns one
zero-based tile per call. Check the legend for scroll origin, repeated
sticky content and scale. Image differences do not affect the exit code.

Use synthetic accounts only. A named state may reference a project-local
Playwright `storageState` file. Keep that file out of Git and public assets.
States with storage or `private: true` require explicit `allowCapture: true`
for images. Use `masks` with required CSS selectors for sensitive regions.
Password fields and `data-verify-sensitive` regions are masked automatically.
Missing required masks prevent capture. Masking cannot recognise all secrets.
Avoid logging image responses. See [MCP agent vision](/docs/features/mcp/#agent-vision)
for per-session rechecks and image delivery.

## `krate fix`

Applies safe codemods for diagnostics with an unambiguous rewrite. Dry-run by
default; `--apply` writes atomically. Files that fail to parse are skipped and
never partially rewritten. Fixes include `KR5002` lowercase event names on
built-in elements (`onclick` -> `onClick`) and `KR7125`, the `tsconfig.json`
`baseUrl` of a 0.4 project (`"./src"` -> `"."`).

```sh
krate fix
krate fix --apply
krate fix ./my-site --apply
```

See [Safe Fixes](/docs/guides/safe-fixes/) for the rewrite list and the manual
path for every other diagnostic.

## `krate migrate`

For **Vue + Vite**, run `krate migrate . --offline --json` from the application
directory. Check for `framework: "vue-vite"`, `mode: "inventory"` and
`canApply: false`. This read-only inventory helps you plan a
[manual Vue port](/docs/guides/migrating-from-vite/#vue-projects).
A Next.js dependency or configuration takes precedence.

The examples and flags below cover **Next.js**. Planning leaves the source
intact. Use `--apply` to write changes. Overwriting existing targets
requires `--force`. Every apply creates a rollback manifest
under `.krate/migrate/<framework>-<timestamp>/`.

```sh
krate migrate nextjs
krate migrate ./my-site
krate migrate nextjs --diff
krate migrate nextjs --apply --install --verify
krate migrate verify ./my-site --serve-check
krate migrate verify ./my-site --browser-check --probe /posts/hello
krate migrate backups ./my-site
krate migrate rollback --latest ./my-site
krate migrate rollback .krate/migrate/nextjs-20261027-190904
```

| Flag | Description |
|------|-------------|
| `--apply` | Write the plan atomically, then move the original Next route trees (`app/`, `src/app/`, `pages/`) into the backup; rollback moves them back |
| `--install` | After `--apply`, run the detected package manager (`pnpm`/`yarn`/`bun`/`npm install`) before `--verify` |
| `--verify` | After applying, build, run checks, and diff the route inventory. Without `--install`, stops before writing when `@krate/core` does not resolve from the project |
| `--serve-check` | With `--verify` or `krate migrate verify`, boot the built site on a local ephemeral port and probe concrete routes. Redirects are counted separately and at least one route must return 2xx |
| `--probe <path>` | Add a concrete local URL path to HTTP verification. Repeat for more examples. Patterns without matching concrete paths are listed under `uncoveredPatterns` |
| `--browser-check` | Include HTTP checks and open successful pages in project-local Playwright Chromium. Fail on redirects, uncaught page errors, hydration errors and failed island markers |
| `--responsive` | Run Chromium at 375 × 812, 768 × 1024 and 1440 × 900. More than one CSS pixel of document overflow fails verification |
| `--compare-origin <url>` | Compare each successful route with an existing original site on an HTTP loopback origin with a port. Implies browser verification |
| `--visual-threshold <percent>` | Set the allowed percentage of changed screenshot pixels from 0 to 100, in whole numbers. Defaults to 1 and requires `--compare-origin` |
| `--generate-content` | Explicitly run the installed Contentlayer or Contentlayer2 generator before verification |
| `--diff` | Use Git to print a patch including moved trees and binary files. Check against clean input with `git apply --check` |
| `--offline` | Skip downloading Google Font files during planning |
| `--skip-libs` | Skip optional third-party library swaps (`framer-motion`, `lenis`, `react-konva`, `@react-three/fiber`) |
| `--backup-dir <dir>` / `--backup <dir>` | Override the backup directory on `--apply`, or select a backup manifest for `krate migrate verify` / `rollback` |
| `--latest` | With `krate migrate rollback`, roll back the most recent backup under `.krate/migrate/` |
| `--clean` | With `krate migrate backups`, remove saved migration backups under `.krate/migrate/` |
| `--force` | Allow overwriting existing target files |
| `--no-update-package` | Leave `package.json` alone. By default the migration rewrites its scripts, adds the `@krate/*` dependencies and removes `next`, `next-auth` and `@next/env` once nothing imports them (`--update-package` is accepted and does nothing) |
| `--report <path>` | Write the plan as JSON before applying |
| `--json` | Print the plan, apply result, verification, or backup list as JSON |

Migration reports list advisory `prerequisites` with the missing key, category,
file, line and a suggested action. The checks use direct environment reads
and project environment files. Optional keys may appear. Verification also
checks common native bcrypt binary locations. A present key or binary cannot
establish service availability or platform compatibility.

Verification samples up to three examples per dynamic pattern from built
paths and root-relative links in emitted HTML. It scans at most 128 pages
of up to 2 MiB each and 512 links per page. It drops queries and fragments.
Use explicit `--probe` paths for missing examples or data-dependent URLs.
Check `fixtures` for discovered paths and `serveCheck.uncoveredPatterns`
for outstanding coverage. Automatic probes cause local GET requests, so use
a test database and isolated services.

Standalone verification uses the latest saved plan or an explicit backup.
The JSON result includes `ok` and, when run, `serveCheck` (under
`verification` for combined apply). A redirect does not exercise the destination.
Browser checks use fresh contexts and block off-origin HTTP requests.
Install `playwright` and its Chromium browser in the project first.
These probes cover initial loading. Test sign-in, external integrations and
interactions separately.

Review the plan for environment variables and build prerequisites. Verification
does not run arbitrary package build scripts. Install, generation and builds
can execute project code, so use trusted inputs or an isolated environment.
Rollback restores root lockfiles changed by the recorded install and stops
if they were edited afterward. Reinstall dependencies after rollback to
synchronize `node_modules`. Generated content and other script outputs remain.

The Next.js migrator copies App Router and Pages Router pages, layouts, loading
and 404 files, and API route handlers into `src/pages` and `src/api`. App-local
relative imports are copied under `src/migrated/` and their specifiers are
rewritten. It keeps `"use client"` (Krate honors it as a client boundary inside
server component trees) and strips default imports for `next/link`,
`next/image`, and `next/head` (Krate provides those as globals), keeps route
groups, `@slot` directories, `default.tsx` and intercepting `(.)x` segments in
place (the file router understands them), turns `template.tsx` into
`_template.tsx`, maps `next/cache` to `@krate/runtime/server`, translates static
`next.config.*` redirects/rewrites/headers/basePath/images, maps static root metadata to
`site` config, wraps static page metadata in `<Head>`, and rewrites
`middleware.ts` to the web `Request`/`Response` API, including static matchers
and cookie/IP/geo shims. `next/navigation` hooks are generated into a
compatibility helper on the Krate router (`notFound`/`redirect` get a hook-free
server helper), `next/headers` maps to `@krate/runtime/server`, and common
`next/server` API helpers become `Request`/`Response`, simple `next/dynamic`
loaders become React `lazy()`, and `next/font/google` imports use a generated
helper/stylesheet. It generates
`krate.config.ts` when missing, merges missing Next-derived keys into an existing
config, merges/generates `tsconfig.json`, rewrites project modules reached from routes
(including through tsconfig path aliases) in place, renames `NEXT_PUBLIC_*` reads
to `KRATE_PUBLIC_*` without copying values, and
reports everything it will not rewrite. It also updates `package.json` (Krate
scripts, the `@krate/*` dependencies the migrated code imports, and the removal of
`next`, `next-auth` and `@next/env` when nothing imports them; the file is backed up
and never needs `--force`) and prints the install command as the last manual step.
Other existing targets require `--force`. A file in a moved route tree that a
sibling workspace package references (a shared stylesheet, say) stays at its old path
as a stub that imports or re-exports the moved file. It never deletes the
original Next.js tree. See [Migrating from Next.js](/docs/guides/migrating-from-nextjs/).

## `krate inspect`

Builds the site and prints its machine-readable model - every route with its
render mode, source file, dependency/dependent edges, and emitted output files:

```sh
krate inspect            # human-readable listing
krate inspect --json     # machine-readable (pipeable; build chatter suppressed)
```

The `--json` form emits a single JSON document on stdout:

```json
{
  "root": ".",
  "routes": [
    {
      "route": "/about",
      "source": "src/pages/about.tsx",
      "mode": "ssg",
      "built": true,
      "dependencies": ["src/pages/about.tsx", "src/_layout.tsx"],
      "outputs": ["about/index.html"],
      "bytes": 5120
    }
  ],
  "files": { "src/pages/about.tsx": ["/about"] }
}
```

`files` maps each depended-on source file to the routes that reference it (what
links here). The same model backs the MCP `explain` tool and the
`krate://graph` resource - see [MCP Server](/docs/features/mcp/).

## `krate config`

```sh
krate config [dir] [--mode <mode>] [--config <path>] [--schema]
```

Prints the fully resolved configuration (defaults applied, `site` folded into
`seo`, plugin options, absolute paths) as JSON. `--schema` prints a JSON Schema
for `krate.config.*` instead; builds also write `.krate/config.schema.json` so
editors can use it via `$schema`. Config files may be `krate.config.ts`, `.js`,
`.mjs`, or `.json`.

## `krate deploy`

Builds the site and writes host adapter files so `outDir` can be uploaded as-is:

```sh
krate deploy --target netlify
krate deploy --target vercel
krate deploy --target cloudflare
krate deploy --target gh-pages
krate deploy --target docker
krate deploy --target node
```

| Target | Files written |
|--------|---------------|
| `netlify`, `cloudflare` | `_redirects` (from `redirects`/`rewrites`), `_headers` (from `headers`) |
| `vercel` | `vercel.json` at the project root (redirects, rewrites, headers, `outputDirectory`) |
| `gh-pages` | `.nojekyll`, `404.html` |
| `docker` | `Dockerfile` + `.dockerignore` at the project root (runs `krate serve`) |
| `node` | `dist/.krate/server/server.mjs`, a plain Node server (SSR, ISR, API routes, actions, middleware; no Krate binary) |

For a project with server features, `vercel`, `netlify` and `cloudflare` write
the server as well: `.vercel/output/` (Build Output API v3, with a Node.js
function), `netlify/functions/krate.mjs` + `netlify/server/krate-server.mjs` + `netlify.toml`, and
`.krate/deploy/cloudflare/worker.mjs` + `wrangler.jsonc`.

Go and Rust API routes and a custom API sidecar cannot run on the
serverless targets: `krate deploy` fails naming them (use `--target docker`).
Static-only hosts (`gh-pages`) fail for projects with server features unless you
pass `--static-only`, which publishes only the static pages.

An unknown `--target` fails before the build starts, listing the valid targets.

See [Deployment](/docs/guides/deployment/) for details.

## `krate doctor`

Prints the krate and toolchain versions, the resolved config, runtimes, and the
cache directory. It exits with status 1 when the config does not load or the
cache directory cannot be written, so it can gate a CI step; missing optional
tools only print. It also warns when the installed `@krate/core` and the running
binary are different versions.

`krate doctor --fix` repairs what it can and says what it did:

| Problem | Fix |
|---------|-----|
| Installed `@krate/core` is older than the running binary | Runs [`krate upgrade`](#krate-upgrade) to the binary's version. A newer package is not downgraded; use `krate upgrade --global` to update the binary |
| `.krate` or the output directory is missing from `.gitignore` | Appends the missing entries (only inside a git repository) |
| The `.krate` build cache was written by an incompatible krate version, or cannot be read | Removes `.krate/cache` |
| The project has Rust API routes (`src/api/*.rs`) but no `Cargo.toml` | Writes one, so that rust-analyzer finds the routes and `cargo add` works. An existing file is never changed |

Without `--fix`, doctor lists the issues it could fix. A fix that fails makes the
command exit with status 1.

## `krate upgrade`

Moves every `@krate/*` package your `package.json` declares to one version, so
the packages never drift apart:

```sh
krate upgrade                 # the newest version of your channel (see below)
krate upgrade 0.7.0-beta.1            # a specific version
krate upgrade next            # a dist-tag
krate upgrade --dry-run       # show the plan and the commands, change nothing
krate upgrade --global        # upgrade the globally installed CLI instead
```

Without a version it never moves anything back. A project on a release goes to
`latest`. A project on a prerelease, such as `0.7.0-alpha.3`, follows the dist-tag
of its channel (`alpha`, `beta`, `rc`) and goes to `latest` once that is newer.
`--global` goes by the version of the krate you run. Name a version or a tag to
switch channels or go back: `krate upgrade latest`.

It resolves a dist-tag such as `latest` with the npm registry (the one in
`npm_config_registry`, else the public registry), prints each package's installed
version next to the target, and runs your package manager (found from the
`packageManager` field or the lockfile): `npm install`, `pnpm add`, `yarn add` or
`bun add`, once for dependencies and once for dev dependencies. In a pnpm
workspace root it adds `-w`. Packages already at the target are left alone, and so
are packages of the same repository (`workspace:`, `link:`, `file:`). A project
that declares no `@krate/*` package is pointed to `--global`.

On Windows, where a running program cannot be replaced, the running `krate.exe` is
first moved to the temporary folder and a copy left in its place. The next krate
deletes it.

Passing a directory (`krate upgrade ./site`) targets another project. See
[Upgrading](/docs/guides/upgrading/) for what changes between versions.

## `krate info`

Prints a Markdown report to paste into a bug report: the krate version, OS and
architecture, Node version, the package manager and its version, the
installed `@krate/*` package versions, and a short config summary (output mode,
runtime, directories, base path, plugin names).

```sh
krate info
krate info --json
```

The report holds no environment variables and no config values beyond those
structural settings, and the home directory is shown as `~`. A config that fails
to load is reported instead of failing the command.

## `krate plugin add`

Installs a plugin package with the project's package manager and prints the
import and `plugins` entry to add to `krate.config.ts`, which it does not edit:

```sh
krate plugin add krate-plugin-rss
krate plugin add @scope/plugin@^1.2 ./my-site
```

The name of the plugin's factory in the snippet is a guess from the package
name; check the plugin's README. Installs are stopped after 30 minutes
(`KRATE_INSTALL_TIMEOUT`). Go binary plugins (`runtime: "go"`) are not supported:
the command says so and exits with status 1, and a build whose config lists one
fails.

## `krate explain`

Prints what a diagnostic code means and how to fix it, with a link to its entry in
the [diagnostics reference](/docs/reference/diagnostics/):

```sh
krate explain KR7110
krate explain 7110 --json
```

The code is case-insensitive and the `KR` prefix is optional. An unknown code
fails and lists the nearest registered codes. `--json` prints the code, title,
explanation and docs URL as JSON.

## `krate clean`

Removes the output directory (`dist`) and the compiler cache (`.krate/cache`),
and prints how much space each removal freed:

```sh
krate clean           # dist and .krate/cache
krate clean --dist    # only the build output
krate clean --cache   # only the compiler cache
krate clean --all     # dist and the whole .krate directory
```

`--all` also removes the generated types, sidecar manifests and run logs under
`.krate`; the next `krate dev`, `build` or `types` writes the types again. Do not
run it while `krate dev` is running.

`krate clean` refuses to run when `outDir` is, or contains, the project root,
`pagesDir` or `publicDir` (for example `outDir: "."`), so a misconfigured
output directory cannot delete your sources. `krate build` applies the same check.

## `krate go:init`

Sets up the Go workspace so editors resolve the helper imports
(`github.com/kratejs/krate/packages/compiler/goext/...`) for Go API routes. It:

- vendors the helper module under `.krate/goext`,
- writes a project `go.mod` (only when one is absent) and a `go.work`,
- adds `.krate/types` to your `tsconfig.json` `include`.

```sh
krate go:init
```

Safe to run repeatedly; it never overwrites an existing `go.mod`, `go.work`, or
user-authored workspace. See
[API Routes](/docs/features/api-routes/).

## `krate version`

Prints the version of the native compiler binary (`krate v<version> (rust)`), which is
the code that actually runs. `krate --version` and `krate -v` do the same. When
it differs from the `@krate/core` npm package, a warning goes to stderr; reinstall
to get the matching platform package.

## `krate mcp`

Starts the agent-native MCP server over stdio, exposing the compiler to AI
agents (tools, resources, and structured diagnostics).

```sh
krate mcp
krate mcp ./my-site
krate mcp --allow-tasks dev,browser     # enable dev_server, page_check, browser_eval
krate mcp --tools all                   # list every tool, not just the core profile
krate mcp install --allow-tasks typecheck   # write client configs that start the server with typecheck enabled
krate mcp install --client codex,gemini     # also: opencode, windsurf (user-level), all
```

| Flag | Description |
|------|-------------|
| `--http` | Serve Streamable HTTP at `/mcp` instead of stdio |
| `--host`, `--port`, `--token` | HTTP bind address, port (default 7331) and bearer token |
| `--root N=P` | Add a read/index workspace root (repeatable) |
| `--allow-tasks L` | Enable tools that run project code (`dev`, `browser`, `typecheck`, `format`, `test`); adds to `allowTasks` in `.krate/mcp.json` |
| `--tools P` | Tool profile: `core` (default) or `all` |

See [MCP Server](/docs/features/mcp/) for client setup and the tool/resource
reference.

## Build output

A production build produces:

```
dist/
  index.html                 # pre-rendered pages (one per route)
  docs/...                   # plugin-generated pages (e.g. the docs site)
  index.<hash>.js            # per-page hydration bundles
  styles.<hash>.css          # page CSS, one file per shared source (theme, components, page)
  chunks/runtime.<hash>.js   # shared runtime chunk
  chunks/router.<hash>.js    # SPA router, loaded by the runtime once the page has settled
  .krate/manifest.json       # page + SSR/ISR metadata (build metadata, not published)
  _krate/images/...          # processed <Image> variants
```
