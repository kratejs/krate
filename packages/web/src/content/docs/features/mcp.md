---
title: MCP Server (Agent-Native)
order: 16
description: Expose the Krate compiler, the running dev server and the compiled site to AI agents over the Model Context Protocol with krate mcp.
sidebar:
  label: MCP Server
  order: 14
---

# MCP Server (Agent-Native)

`krate mcp` starts an [MCP](https://modelcontextprotocol.io) (Model Context
Protocol) server that exposes the Krate compiler to AI agents. The agent talks
to the real compiler - routes, AST, diagnostics, content graph - instead of
grepping a filesystem.

The server speaks **JSON-RPC 2.0 over stdio** and has **no external
dependencies**.

## Setup

### Quick setup (`krate mcp install`)

Write project-scoped MCP client configs in one command:

```sh
krate mcp install
```

By default this writes three project-scoped files:

- `.mcp.json` (Claude Code: `mcpServers.krate`)
- `.cursor/mcp.json` (Cursor: `mcpServers.krate`)
- `.vscode/mcp.json` (VS Code: `servers.krate` with `"type": "stdio"`)

The entry runs `krate mcp` when `krate` is on your PATH. When the project has
`@krate/core` installed locally it runs `npx --no krate mcp` instead (wrapped in
`cmd /c` on Windows), so clients find the project's own binary; `--no` stops npx
from installing anything, because the npm package named `krate` is unrelated.
Run it as `npx krate mcp install` if `krate` is not on your PATH.

Existing files are merged in place, preserving other servers and top-level keys.
If a `"krate"` entry already exists with different settings, it is left
untouched with a notice unless you pass `--force`. Invalid JSON files are never
overwritten.

Other clients are written only when you name them with `--client` (a name, a
comma list, or `all` for every project-scoped client below):

| Client | File | Entry |
|--------|------|-------|
| `gemini` | `.gemini/settings.json` | `mcpServers.krate` with `command` and `args` |
| `opencode` | `opencode.json` | `mcp.servers.krate` with `"type": "local"` and `command` as one array |
| `codex` | `.codex/config.toml` | `[mcp_servers.krate]` table with `command` and `args` (Codex loads project config in trusted projects only) |
| `windsurf` | `~/.codeium/windsurf/mcp_config.json` | `mcpServers.krate`; user-level, so it is never part of `all` or the default |

`--allow-tasks` is added to the args of every client format. The Codex file is
TOML and Krate has no TOML parser here, so it only appends a new
`[mcp_servers.krate]` table (or, with `--force`, replaces an existing krate
table and its sub-tables) and leaves every other line alone. When it cannot do
that safely, for example an inline or bare `mcp_servers` table or a multi-line
string, it writes nothing and prints the snippet to add by hand.
`windsurf` edits a file under your home directory, so name it explicitly, and
use `--dry-run` first if you want to see the change.

```sh
krate mcp install --client claude    # one client
krate mcp install --client codex,gemini   # a list
krate mcp install --client all       # every project-scoped client
krate mcp install --dry-run          # preview without writing
krate mcp install --force            # replace an existing differing krate entry
krate mcp install --allow-tasks typecheck   # also enable gated tools (dev, browser, typecheck, format, test)
```

New apps from `create-krate-app` already ship a `.mcp.json` that starts the server
with `--allow-tasks typecheck`, so agents have the `typecheck` tool from the first
session. The opt-in lives in the committed client config because `.krate/mcp.json`
is gitignored in scaffolds. For an existing project, `krate mcp install
--allow-tasks typecheck` writes the same flag into each client config (an existing
`"krate"` entry that differs only by this flag needs `--force` to be replaced).

Newly scaffolded apps from `create-krate-app` include a `.mcp.json` that uses
the `npx --no` form.

### Manual and HTTP setup

You can also register the server manually in your agent/editor config. The
working directory (or a trailing path argument) selects the project root.

For clients that support **Streamable HTTP** instead of stdio:

```sh
krate mcp --http --port 7331 --token "$KRATE_MCP_TOKEN"
```

The HTTP endpoint is `http://127.0.0.1:<port>/mcp`. POST JSON-RPC requests to
it; GET opens an SSE keepalive stream. It binds to localhost by default and
requires the bearer token when one is configured. stdio remains the default.

Add read/index roots for a multi-root workspace with repeatable `--root`:

```sh
krate mcp --root docs=../docs --root ui=../packages/ui
```

The primary project remains the build and write root; extra roots are available
to `search_project`, `list_files`, `read_file`/`read_files`, `find_references`,
and `workspace_symbols`. Their paths are returned as `root:path`.

### Claude Desktop / Claude Code

`claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "krate": { "command": "krate", "args": ["mcp", "/abs/path/to/site"] }
  }
}
```

Omit the path to use the current working directory: `"args": ["mcp"]`.

### Cursor / VS Code / Gemini CLI

The shape is the same, under the client's own key. `krate mcp install` writes
these files, plus the opencode, Codex and Windsurf formats listed above:

- Cursor - `.cursor/mcp.json`
- VS Code - `.vscode/mcp.json` (under `"servers"`)
- Gemini CLI - `.gemini/settings.json`

```json
{
  "mcpServers": {
    "krate": { "command": "krate", "args": ["mcp"] }
  }
}
```

## Breaking change

`edit_ast` has been removed. Edit source directly with `edit_file`,
`apply_patch`, or `batch_edit`; use `read_page` with `format: "ast"` only for
inspection. Applied edits are transactional and reversible with `undo`.

## Tools

Krate ships 64 tools. They fall into groups, and each tool has a JSON
input schema, a description written for model tool selection, and bounded output
(`limit` and `cursor` on every list).

### Tool profiles

Every listed tool costs the agent context on every request, so by default the
server lists the **core** profile and leaves out:

- tools another tool covers: `get_history` (alias of `list_changes`),
  `list_changes` (use `git_diff`; `undo` still reverts MCP edits), `explain`
  (use `explain_page` and `impact`) and `apply_fix` (use `edit_file`);
- one-off migrations: `upgrade`, and `migrate_nextjs` unless the project is a
  Next.js app (see below);
- the visual editing tools `jsx_inspect`, `jsx_edit` and `list_components`,
  which visual editors call by name (agents edit code with
  `edit_file`);
- tools that run project code and are not enabled in `allowTasks`:
  `dev_server`, `page_check`, `browser_eval`, `verify_layout`, `page_vision`, `verify_recheck`, `typecheck` and `format_file`.

The server's `instructions` name every unlisted tool and how to get it, so an
agent can tell you when a task needs one. List everything with
`krate mcp --tools all` or `"tools": "all"` in `.krate/mcp.json`, and enable the
gated tools for a session with `--allow-tasks`:

```json
{
  "mcpServers": {
    "krate": { "command": "krate", "args": ["mcp", "--allow-tasks", "dev,browser,typecheck"] }
  }
}
```

### Live app (the running `krate dev`)

| Tool | Description |
|------|-------------|
| `dev_server_status` | Is `krate dev` running (URL, pid, last build ok, pending build and browser errors) |
| `get_errors` | Build errors with KR codes and file:line:col, browser runtime errors with stacks, and server errors from the dev log; falls back to a fresh build when no dev server is running |
| `get_logs` | Tail of the dev server log with `grep`, `level` and `since` filters; secrets are redacted |
| `dev_server` | Start, stop or restart `krate dev` as a child of the MCP server (dry-run by default; needs `dev` in `allowTasks`) |
| `get_server_action_by_id` | Resolve a server action id to its export, file, line and endpoint |

### Page truth

| Tool | Description |
|------|-------------|
| `explain_page` | Render mode and why, layouts, component tier of every module and the rule that decided it, islands, build-time-only modules, and exact JS/CSS bytes (raw and gzip) |
| `why_hydrated` | Why a page ships JavaScript, with file:line evidence, the import chain to each hydrating module and concrete suggestions |
| `why_in_bundle` | The import chain from every route that reaches a file or npm package, and whether a server component keeps it out of the browser |
| `list_islands` | Client components and npm package islands, ranked by how many routes pay for them |
| `get_page_metadata` | Route, mode, layouts, segment pages, metadata exports and the built `<head>` with missing SEO basics |
| `get_rendered_html` | The built HTML of a route (head, body or visible text) in byte-bounded chunks |
| `render_preview` | Structural preview without a browser: outline, landmarks, links, images without alt, forms, text |
| `read_page` | A page's source, kind-tagged AST document, or rendered HTML (`format` selectable) |
| `list_routes` | Every route with source file, render mode, and dynamic params |
| `explain` | A route from the compiled site graph: dependencies, dependents, emitted output files |

### Project truth

| Tool | Description |
|------|-------------|
| `get_project_metadata` | Package, framework versions, Node, directories, route counts by mode, API routes, actions, middleware, build and dev server state, MCP policy |
| `get_config` | The resolved config as dotted keys, each tagged with its source (config file, tsconfig, default) |
| `list_api_routes` | API routes with language, HTTP methods read from exports, params, and Go-over-TypeScript shadowing |
| `list_middleware` | `middleware.ts` matchers (test a path with `path`), plus config redirects, rewrites and headers |
| `list_actions` | Every `"use server"` export with its stable id |
| `list_collections` | Content collections with entry counts, sample slugs and frontmatter schema |
| `env_check` | Declared vs used environment variables, missing, unused, secret-like `KRATE_PUBLIC_` names; names only, never values |
| `bundle_report` | Output size by type, largest assets, per-route cost, and routes over the `checks.budget` limits |
| `compat_check` | Whether an npm package fits Krate, from its metadata and the compatibility docs |
| `read_content` | Content-collection entries: list a collection or read one entry |
| `search_docs` | Search Krate's built-in framework docs (ranked, via the docfind engine) |

### Quality and diagnostics

| Tool | Description |
|------|-------------|
| `build` | Build the site; returns diagnostics and a per-route summary |
| `check` | Run the quality gates (a11y/SEO/perf); builds first when needed |
| `audit_page` | The quality gates filtered by category, severity or route, paginated, with rule ids and hints |
| `get_diagnostics` | Run build/check and return structured diagnostics with file, range, code, severity, hint and a matching codemod |
| `explain_diagnostic` | A KR code explained: why it is reported, what to do, and whether `apply_safe_fixes` repairs it |
| `typecheck` | `tsc --noEmit` after generating route types, as structured file:line diagnostics (needs `typecheck` in `allowTasks`) |
| `run_task` | Run an allowlisted task: build, check, test, or typecheck |
| `upgrade` | Guided 0.4 to 0.5 upgrade: version check, `krate fix` codemods, script/Dockerfile/CI scan, build errors; dry-run by default |
| `migrate_verify` | Build and check against the latest saved migration plan or a project-relative `backupDir`. Missing plans fail verification |
| `migrate_nextjs` | Plan a Next.js to Krate migration: files, route inventory, conflicts, manual decisions; writes nothing |
| `verify_layout` | Check responsive geometry and declared contracts |
| `page_vision` | Render a bounded image and evidence legend |
| `verify_recheck` | Replay previous cases against current output |
| `page_check` | Open a route in headless Chromium: console, page errors, failed requests, timing, accessibility tree, screenshot |
| `browser_eval` | `page_check` plus an expression evaluated in the page |

### Code intelligence

| Tool | Description |
|------|-------------|
| `search_project` | Search project source/content with literal or regex queries, globs, context, and limits |
| `read_files` | Read several project files in one call with byte caps |
| `find_references` | Semantic references to a symbol from the incremental workspace index |
| `workspace_symbols` | Search declarations across the primary and extra workspace roots |
| `impact` | Show routes affected by a file, or a route's dependencies/dependents |
| `git_diff` | Working-tree changes since the last commit: changed and untracked files plus a bounded diff against HEAD; protected files are named but never diffed |
| `list_changes` / `get_history` | Recent MCP transactions for audit and undo (`--tools all`) |

### Editing

| Tool | Description |
|------|-------------|
| `create_page` | Create a page from a template; returns a diff (dry-run by default) |
| `edit_file` | Edit any project file's source directly (full replace, find+replace, expected hash/mtime); returns a diff |
| `apply_patch` | Apply a unified diff to one or many files atomically; returns a diff |
| `batch_edit` | Apply structured create/replace/delete/move operations atomically |
| `undo` | Undo the most recent transaction (or one by ID) |
| `format_file` | Format a file with the project's prettier or biome; returns a diff |
| `apply_fix` | Apply an explicit find/replace repair to a diagnostic finding |
| `apply_safe_fixes` | Preview or apply conservative codemods, optionally filtered by codes and paths |
| `list_files` | List project files (skips `node_modules`/`.git`/`dist`), with an optional `glob` |
| `read_file` | Read any project file by path (text + language, or a binary marker) |
| `create_file` | Create a new file (refuses to overwrite; parse-gated); returns a diff |
| `delete_file` | Delete a file (files only) and warn about remaining importers; preview unless `apply` |
| `move_file` | Move/rename a file and update the imports that point at it; preview unless `apply` |
| `create_component` | Scaffold a component (`client`/`static`/`server`, optional CSS); returns a diff |
| `create_content` | Create an entry in a content collection, validated against its schema; returns a diff |
| `edit_content` | Edit a content entry (full replace, frontmatter rewrite, or find+replace); schema-checked |

### Visual editing (`--tools all`)

| Tool | Description |
|------|-------------|
| `jsx_inspect` | Describe the JSX element at a source location: attributes, class tokens, style entries, children, `.map`/conditional context, enclosing component, imports |
| `jsx_edit` | Edit that element with structured ops (attributes, classes, style, text, move, remove, insert with imports, extract component); returns a diff |
| `list_components` | The components the project exports, with props read from their TypeScript types and their JSX usage counts |

Every tool advertises [annotations](https://modelcontextprotocol.io/specification/2025-06-18/basic/tools#tool-annotations)
(read-only, additive, destructive) so clients know what to auto-approve and
what to flag for confirmation.

### Live app tools

`krate dev` writes `.krate/dev-server.json` (its URL and pid) when it starts and
mirrors its console output to `.krate/dev.log`, one timestamped line per line of
output. The MCP server finds the running dev server through the first file and
reads its build state and recent browser errors from the loopback-only
`/__krate/state` endpoint, so the answers come from the process you are looking
at, not from a second build.

- **`get_errors`** returns build errors (KR code, `file:line:col`, hint and the
  source line), runtime errors reported by open browser tabs (message and a
  trimmed stack), and server-side errors found in the dev log (render, middleware
  and API sidecar failures from the last 15 minutes, `sinceMinutes` changes the
  window). Without a running dev server it runs a fresh build and reports build
  errors only, and says so. Use `kind` to pick one source.
- **`get_logs`** reads `.krate/dev.log` with `lines`, `grep`, `level` and `since` (a duration such as `10m`, or an RFC 3339 time).
  Environment secrets and the absolute project path are removed.
- **`dev_server`** starts, stops or restarts `krate dev` as a child of the MCP
  server. It is a dry-run until `apply: true`, it needs `"dev"` in `allowTasks`
  (it runs project code), it is off in `readOnlyMode`, it refuses to start a
  second server, and it only stops a server it started itself. The child is
  stopped when the MCP server exits.
- **`dev_server_status`** says whether a server is up, its URL, whether the last
  build passed and how many errors are pending.

A typical loop: `dev_server` (start) -> edit with `edit_file` -> `get_errors` ->
fix -> `get_errors` clean. Every `edit_file` is reversible with `undo`.

### Page tools

`explain_page`, `why_hydrated`, `why_in_bundle` and `list_islands` read the page
sources with the same import resolution as the bundler (relative imports,
extensions, `index` files, tsconfig `paths` aliases) and classify every module's
component tier with the documented priority: decorator, leading directive, file
name, config lists, directories, `async`, then client. They need no build.
`explain_page` adds the exact bytes (raw and gzip) of the JS and CSS the built
page loads when the site is built. File sizes of modules are source sizes; the
bundle sizes are the per-asset ones.

`why_hydrated` separates component hydration from the shared runtime: a page with
no hooks, signals or handlers but a script tag is reported as loading runtime
features only. A `client:visible` or `client:idle` directive on a child does not
make the page that writes it hydrate; it defers that child.

`get_rendered_html` and `render_preview` read the built documents. They never
start a server, so they are quick and safe on large sites; `render_preview` gives
the outline, landmarks, links, images without alt text, forms and the opening
text, enough to check what a page says.

### Project tools

`get_config` flattens the resolved config into dotted keys and tags each with its
source. A value equal to the built-in default is `default`; one that differs came
from the config file or, for `pathAliases`, tsconfig. Paths are relative and keys
named like secrets are redacted.

`env_check` is built so a secret cannot leak: it reads `.env*` files only for the
variable names, scans source for `process.env.X`, `process.env["X"]` and
`import.meta.env.X`, and reports names with `file:line`. It flags variables the
code reads but nothing declares, declared variables nothing reads, secret-looking
names with the `KRATE_PUBLIC_` prefix (their values are inlined into client
JavaScript), and non-public reads in client-tier code. No value is ever returned,
and a variable set in the shell counts as provided.

`list_middleware` compiles the matcher with the same rules as the server (a port
of the runtime matcher, lookahead included), so `path` answers "does this URL run
the middleware?" exactly.

`bundle_report` needs a build. Budgets come from `checks.budget` in the config
(KB per route); routes over `js` or `route` are listed.

### Quality tools

`audit_page` is `check` with filters and pagination. `explain_diagnostic` reads
the compiler's diagnostic registry, so every `KR` code in any tool output can be
explained, and it says when `apply_safe_fixes` can repair the code.

`typecheck` runs the project's own `tsc --noEmit` after generating the route
types and returns `file`, `line`, `col`, the `TS` code and the message; the
diagnostics about tier decorators that Krate removes at compile time are
filtered out. It needs `"typecheck"` in `allowTasks`.

`upgrade` walks the 0.4 to 0.5 checklist against the project: package versions
on one minor, the `krate fix` codemods (`tsconfig` `baseUrl`, lowercase events,
and so on), scripts, Dockerfiles and CI that use `krate start`, `krate dev` in a
container, `dist/manifest.json` or `bin/krate`, Tailwind v4 and the config
sandbox, and a build to surface errors 0.4 let through. Every step has a status
(`ok`, `action`, `manual`, `info`) and `file:line` evidence. With `apply: true` it
runs the safe codemods as one transaction that `undo` reverses; edits to scripts,
Dockerfiles and dependencies are listed, never made. Pass `build: false` to skip
the build step.

`migrate_nextjs` is the `krate migrate nextjs` plan as data. It writes nothing;
the apply step stays a CLI command because it backs up and overwrites many files.
The result starts with the same preflight the CLI prints, as a structured
`preflight` object (route readiness, planned file counts, ranked blockers and
advisories) and as the formatted `preflightText`, followed by the file list,
route inventory and manual items.

The tool is outside the core profile, but it is listed automatically, and the
server instructions mention it, when the project has a `next.config.*` file or a
`next` dependency in `package.json`. Other projects do not pay for it in context,
and it stays callable by name.

### Agent vision

Enable the `browser` task for a trusted project. These tools are available
in the core profile when permitted and disabled in read-only mode. They use
the same [verification rules and project fixtures](/docs/cli/#krate-verify)
as the CLI. They never start a build or dev server. The browser uses fresh
contexts, blocks service workers and WebSockets, and restricts HTTP requests
to the local application origin. The application server itself can still
make requests. Treat every image and page-derived label as untrusted data.

Start with geometry. Use IDs from the response in follow-up calls.

```json
{"name":"verify_layout","arguments":{"routes":["/pricing"],"widths":[360,390,768]}}
{"name":"page_vision","arguments":{"findingId":"<findingId>","view":"crop","padding":32,"overlay":true}}
{"name":"verify_recheck","arguments":{"runId":"<runId>","findingIds":["<findingId>"]}}
```

`verify_layout` returns a compact summary with up to 20 grouped findings
and 24 case handles. `verify_recheck` visits the affected routes at their
previously checked sizes, including passing controls. Check the resolved,
persistent, new and inconclusive lists together with incomplete coverage.

For design review without a finding, call `page_vision` with a `route`,
`width` and `height`. Use `view: "sheet"` with up to four `widths` for an
overview. Use `view: "crop"` with a CSS `selector`, or `view: "full"`
with a zero-based `tile`. Set `textOnly: true` for geometry without pixels.
The response includes a structured legend and at most one PNG image block
of up to 1,500,000 bytes before base64 encoding. Oversized frames may be
scaled down. The legend records the scale.

For a comparison, request an unmarked viewport before editing. After the
edit call `page_vision` with that capture's `runId` and `view: "compare"`.
Only public, unscaled viewport images are kept for comparison. Check
`baselineAvailable` before interpreting a pair. A replay renders the current
page. Handles last up to ten minutes or six runs within one server session.
HTTP clients must reuse their session ID. After expiration, supply a route
and viewport again. No credentials or executable steps belong in tool arguments.

### Browser tools

`page_check` and `browser_eval` drive the **project's own Playwright install**:
Krate adds no browser dependency to the binary. They need Node.js, `playwright`
resolvable from the project, an installed Chromium, and `"browser"` in
`allowTasks`. Without Playwright they fail with the exact install commands
(`npm i -D playwright && npx playwright install chromium`).

The page opens on the running dev server, or, when none is running, on a static
server over the build output (request-time pages need the dev server). Requests
to any other origin are aborted, so an expression cannot send data out of the
machine. The result has console messages, uncaught page errors, failed requests,
4xx/5xx responses, load timing, JS bytes, the number of blocked external
requests, optionally the accessibility tree (`aria`) and a PNG screenshot as an
image block, and for `browser_eval` the JSON value of the expression.

### Read tools

`list_routes`, `read_page`, `read_content`, `search_docs`, `build`, and `check`
never write source files.

`read_page` lets the agent choose what it needs with `format` (default `source`):

- `source` - the raw file text, so the agent can read and edit the actual page.
- `ast` - the **kind-tagged AST document** (the same format JS plugins
  receive), with `lossyTypes` reporting TypeScript constructs the parser drops.
- `html` - the rendered output when the site has been built.
- `all` - source, AST, and rendered HTML together.

`read_content` lists a collection's entries (slug, project path, frontmatter)
when `collection` alone is given, or returns a single entry's raw file, parsed
frontmatter, and markdown body (plus rendered HTML for `.md`) when `slug` is
added.

`search_docs` searches **Krate's own framework documentation** - the content
that powers the docs site - which is embedded into the compiler at build time,
so it works the same from any project and offline. It is backed by the
[docfind](https://github.com/microsoft/docfind) implementation in Rust. Results
are ranked, and each hit carries a short `excerpt`, a `slug`, and a `resource`
(`krate://docs/{slug}`) for reading the whole page.

Without MCP, an agent can read the same pages from disk. The optional
[`@krate/docs`](https://www.npmjs.com/package/@krate/docs) package ships them as
Markdown in `node_modules/@krate/docs/docs/`, with an index of every page at
`node_modules/@krate/docs/INDEX.md`. Install it with `npm i -D @krate/docs`, at
the same version as `@krate/core`. No scaffold or other package depends on it,
and the scaffolded `AGENTS.md` tells agents to use `search_docs` first, then this
folder, then https://kratejs.com/llms.txt.

- `limit` caps the number of hits (default 8).
- `maxChars` sizes the `excerpt` window (default 240); it only affects the
  excerpt, never the full text.
- `full: true` adds a `content` field with up to 6000 characters of each hit's
  cleaned text (24000 across all hits); a cut page is marked
  `contentTruncated`.
- `slug` (from a hit) returns that one page's cleaned text in 12000-character
  chunks; pass the returned `nextOffset` as `offset` for the next chunk. This
  reads a whole page in clients that cannot read MCP resources.

Results are JSON objects (`{ query, results }`; `list_routes` returns
`{ count, routes }`), so clients that validate `structuredContent` accept them.

It does **not** scan the current project's content; use
`read_content`/`krate://content` for that.

### Config changes

Tools read the resolved config loaded when the server started. After
`krate.config.*`, `tsconfig.json` or a relative `extends` file changes on disk,
the next tool call reloads it, so `build`, `check` and `get_config` see an edit
made with `edit_file` (or any editor) without restarting the server. If the
edited config does not load, tools keep the last config that loaded and say so
at the top of their output.

### Context tools

`search_project` walks project source and content files, honors the policy and
ignored directories, and returns matches with surrounding context. Use `regex`
for patterns, `glob` to scope paths, and `context`/`limit` to control payload
size.

`read_files` is the batch form of `read_file`, with per-file byte caps.

`get_diagnostics` runs a build (and, unless `check: false`, the quality checks)
and returns structured entries: code, severity, file, line/column, route,
message, hint, and `source` - `build` for compile errors that fail the build,
`check` for a11y/SEO/performance findings on the built pages. A `summary` and
`counts` keep the two apart, so an agent fixing a broken build does not wander
into unrelated warnings. It also includes the build output and whether the
build succeeded. A `codemods` array
lists conservative safe rewrites with their exact location and from/to text.
Pass `codes` and/or `paths` to `apply_safe_fixes` to apply only that subset
(dry-run unless `apply: true`).

`find_references` and `workspace_symbols` share an incremental semantic index.
The index parses TS/JS/TSX/JSX declarations, imports, exports, identifiers, and
JSX component references, so comments and string literals are not reported as
references. Files are re-indexed only when their size or mtime changes.
`workspace_symbols` returns declaration kind, exported state, root, path, and
location; `find_references` returns reference/definition/import kinds plus a
`definitions` list.

`impact` uses the compiled site graph to report dependent routes for a file or
dependencies and dependents for a route. Both index queries accept a `root`
filter; multi-root result paths use `root:path`. The primary build/write root is
unchanged by extra roots.

`git_diff` answers "what did I just change": branch, HEAD, each modified, added,
deleted or untracked file, and a unified diff against HEAD capped at `maxBytes`
(default 20000; `path` narrows it to one file or directory). Files the policy
protects, such as `.env`, are listed under `withheld` and never diffed. Outside
a git repository it returns the MCP transaction history instead.

`list_changes` and `get_history` expose recent MCP transactions, including file
lists, timestamps, and undone state.

### File tools

The file tools let the agent discover and manage arbitrary project files
(components, styles, assets), not just pages:

- **`list_files`** lists project-relative paths (skipping `node_modules`,
  `.git`, `dist`, ...). Filter with `glob` (`src/components/**/*.tsx`), scope with
  `dir`/`root`, and set `includeDenied: true` to see policy-denied paths.
  Multi-root paths are returned as `root:path`.
- **`read_file`** returns a file's text with a language hint (or a `binary`
  marker). Sensitive paths are refused (see the policy below). Use `root` or a
  `root:path` target for extra workspace roots.
- **`create_file`**, **`delete_file`**, and **`move_file`** round out the
  lifecycle. `create_file` refuses to overwrite (use `edit_file` to modify) and
  parse-gates editable source; all three default to a dry-run preview.
- **`create_component`** scaffolds a component under
  `src/components/<kebab-name>/`: `kind` selects `client` (imports the runtime),
  `static`, or `server`; `withCss: true` adds a companion `.css` file. Continue
  with `edit_file` for changes.

### Write tools

`create_page`, `edit_file`, `apply_patch`, `batch_edit`, `create_file`,
`delete_file`, `move_file`, `create_component`, `create_content`,
`edit_content`, `apply_fix`, `apply_safe_fixes` and `jsx_edit` **default to a dry-run** that returns a unified diff. Pass
`"apply": true` to write. This gives the agent (and you) an approval step before
anything changes on disk.

All writes go through one transaction layer: edits are validated before commit,
multi-file operations are rolled back on failure, and applied transactions can
be reversed with `undo`. `apply_patch` accepts unified diffs; `batch_edit`
accepts structured operations; both support per-file `expectedSha256` checks.

### Visual editing tools

These tools work on one JSX element at a **source location**: the
`file:line:col` of its opening tag's `<` (1-based line, column in UTF-16
units), the value `data-krate-src` carries in `krate dev` with
[dev source locations](/docs/features/source-locations/) on. They parse with the
compiler's own parser, so a location taken from the page is the element the
tool reads. A file the Krate parser rejects (for example one with a TypeScript
`enum`) is refused.

`jsx_inspect {file, line, col}` returns the element's `tag`, `intrinsic`,
`selfClosing`, `range` and `openingRange`, its `attributes`
(`{name, kind: "string" | "expression" | "spread" | "boolean", text, value | expression, range}`),
`className` (`tokens` of a string literal, editable; of a template literal, the
static whole words; of a `cn`/`clsx`/`cx`/`classnames`/`twMerge` call, its string
arguments), `style` (the entries of a literal style object),
`children` (`{index, kind: "element" | "fragment" | "text" | "expression", tag, text, range, loc}`),
`inMap`, `inConditional`, `dyn`, `movable`, `parent`, `siblings`, the enclosing
`component` (`{name, exported, default, file, range}`), the file's `imports`,
the element's `source` and the file's `sha256`. Every range is
`{start: {line, col, offset}, end: {line, col, offset}}` with byte offsets.

`jsx_edit {file, line, col, ops, apply, expectedSha256, includeSources}` runs `ops` in order and
all or nothing, re-parses the result and only rewrites the spans that change
(the rest of the file stays byte-identical, CRLF files keep CRLF). Locations in
ops refer to the file before the edit. The result names the element's new
location.

| Op | Arguments | Notes |
|----|-----------|-------|
| `setAttr` | `name`, `value: {string}` or `{expression}` | Replaces the attribute or appends it (on its own line when the attributes are one per line) |
| `removeAttr` | `name` | |
| `setClass` | `add[]`, `remove[]` | String-literal `className`/`class` only (created when absent); a template literal or `cn()` call is refused |
| `setStyle` | `set: {camelCase: value}`, `remove[]` | Merges into a literal `style={{...}}`, creating it when absent; values are written as strings, `--custom` properties are quoted |
| `setText` | `index`, `text` | Replaces a static text child (see `children`); `& < > { }` are escaped |
| `move` | `before` or `after: {line, col}` | Moves the element, re-indented, before or after a sibling of the same parent; refused across parents and for `.map` rows |
| `remove` | | Removes a child element (whole lines when it is alone on them); a component's root is refused |
| `insert` | `position: firstChild \| lastChild \| before \| after`, `jsx`, `imports: [{from, names[], default}]` | Inserts parsed JSX, indented to its place; imports merge into an existing declaration of the module without duplicates |
| `extractComponent` | `name`, `path` | Moves the subtree into `export function Name()` in a new `.tsx`/`.jsx` file, copying the imports it uses, replaces it with `<Name />` and imports it; refused when the subtree uses local variables (they are listed) |

For a dry run, set `includeSources: true` to receive the proposed text for
each changed file in `sources`, keyed by project-relative path. The tool
refuses a preview if the text cannot be returned in full. Apply requests
do not include this field in the response.

For a stylesheet import, supply just `{from: "./screen.css"}`. Repeating
that request keeps a single import. For component imports, Krate reuses a
matching binding and refuses the edit if another binding would conflict
with the requested name at the insertion point.

`list_components {query, pages}` lists the components the project's `.tsx`
and `.jsx` files export: `name`, `export` (`"default"` or the name), `file`,
`loc`, `propsType`, `props` (`{name, type, optional, options}`, `options` for a
union of string literals, read from an inline type, an interface or a type
alias of the same file, following `extends` and `&`), `unresolved` (parts of
the props type it could not read, such as imported types) and `usages` (JSX
uses across the project). Pages and layouts are left out unless `pages` is
true.

### Permissions (`.krate/mcp.json`)

By default the agent may read and write any project file - pages, CSS,
components, API routes, content, docs, and config - **except** a small set
of sensitive paths - environment files (`.env*`), private keys (`*.pem`,
`*.key`, `id_rsa`, ...), `.git/`, npm/pypi/netrc credential files, and the policy
file itself. Those require an explicit `allow` entry. A committed policy at
`.krate/mcp.json` customises this:

```json
{
  "allow": ["config/public.env"],
  "deny": ["src/generated/**"],
  "readOnly": ["krate.config.ts"],
  "writeRoots": ["src", "public"],
  "maxFileBytes": 2097152,
  "maxBatchFiles": 50,
  "allowBinary": false,
  "readOnlyMode": false,
  "allowTasks": ["build", "check", "test", "typecheck", "dev", "browser"],
  "tools": "core",
  "auditLog": ".krate/mcp-audit.jsonl",
  "rateLimit": { "requests": 120, "windowSeconds": 60 },
  "allowedHosts": [],
  "redact": ["my-literal-private-value"]
}
```

- **`allow`** overrides the default-deny list (e.g. permit one checked-in
  `.env.example`).
- **`deny`** always wins, even over `allow`.
- **`readOnly`** permits reading but never writing.
- **`writeRoots`** limits writes to these paths. An empty list keeps the legacy
  project-wide behavior; `["src", "public"]` is a safer default for most sites.
- **`maxFileBytes`** and **`maxBatchFiles`** bound memory and transaction size.
- **`allowBinary`** permits binary writes; it is off by default.
- **`readOnlyMode`** disables every write tool, `run_task`, `dev_server`,
  `typecheck`, `page_check` and `browser_eval` for a shared or remote MCP profile.
- **`allowTasks`** gates `run_task` and the tools that run project code:
  `dev` enables `dev_server`, `typecheck` enables the `typecheck` tool, and
  `browser` enables `page_check` and `browser_eval`. The default is `build` and
  `check`. `krate mcp --allow-tasks dev,browser` adds tasks for one session on
  top of this list; new scaffolds pass `--allow-tasks typecheck` in `.mcp.json`,
  and `krate mcp install --allow-tasks typecheck` does the same for existing
  projects. A gated tool that is not enabled is left out of
  `tools/list`, and calling it returns what to enable. Generated/output trees
  (`node_modules`, `dist`, `.krate`, `build`) are never writable.
- **`tools`** selects the listed tool profile: `core` (default) or `all`.
- **`auditLog`** writes redacted JSONL tool-call records. It defaults to
  `.krate/mcp-audit.jsonl`; set it to `"off"` to disable audit logging.
- **`rateLimit`** bounds HTTP requests per client address (default 120 per 60
  seconds). `{ "disabled": true }` turns the limiter off.
- **`allowedHosts`** lets a reverse proxy expose MCP under a public hostname.
  Loopback hosts are always accepted; other `Host` headers are rejected.
- **`redact`** lists extra literal values to mask in tool output and audit logs,
  in addition to environment values with secret-like names.

Read tools may follow a `node_modules/<pkg>` (or `node_modules/@scope/<pkg>`)
symlink to a package outside the project, as pnpm workspaces and `npm link`
create, so an agent can read a dependency's types and README. The link must
point to a directory with a `package.json`, links inside the package may not
lead out of it, and writes never follow it.

Every write also rejects absolute paths and traversal outside the project root,
resolving symlinks so a symlinked directory cannot redirect a write elsewhere.
Path rules are applied to a symlink's own name and to the path it resolves to,
so a link named `notes.txt` that points at `.env` is as protected as `.env`. The
default-deny list, `deny`, `readOnly` and the generated trees match without regard
to case (`.ENV` is `.env` on macOS and Windows); `allow` and `writeRoots` match
exactly.

### Remote operations

For a remote deployment, bind a non-loopback interface and always set a bearer
token:

```sh
krate mcp --http --host 0.0.0.0 --port 7331 --token "$KRATE_MCP_TOKEN"
```

`krate mcp` refuses unauthenticated binding outside loopback. The HTTP handler
also rejects cross-origin browser requests and unexpected `Host` headers, so a
DNS-rebinding page cannot drive a local server. Bearer tokens, secret-looking
environment values, sensitive JSON fields, and policy `redact` literals are
masked in tool output, errors, and audit records.

Hosted health and metrics endpoints are available alongside `/mcp`:

- `GET /healthz` - unauthenticated liveness with uptime and active sessions.
- `GET /metrics` - bearer-protected Prometheus text: request, authorization,
  rate-limit, origin-rejection, and active-session counters.

- **`create_page`** scaffolds a page from a template - `static` (default),
  `content-list`, `detail`, and `blank` (raw source override). For
  content-backed templates you can pass `collection` and a `contentEntry`
  object so the matching markdown entry is authored alongside the page, and
  `withLayout: true` creates a missing `_layout.tsx`. Applying a page also
  regenerates the generated route/content types.
- **`apply_patch`** accepts a unified diff (`---`, `+++`, `@@`) for one or many
  files. Context must match exactly, and the whole patch is rolled back if any
  file fails validation or policy checks. It supports create, modify, delete,
  and rename operations.
- **`batch_edit`** accepts a list of structured operations (`create`, `replace`,
  `delete`, `move`). Each operation may include `expectedSha256`; the batch is
  committed as one transaction.
- **`undo`** restores the most recent applied transaction, or a transaction by
  ID. It refuses if affected files changed afterward unless `force: true`.
- **`format_file`** runs the project's own prettier or biome. Krate has no formatter of its own. It loads project config, so it needs `"format"` in `allowTasks`.
- **`edit_file`** edits the actual file. It takes a `path` (project-relative,
  like `read_file`) or a `route` (a page route like `/about`) plus one of two
  modes:
  - `content` - replace the entire file (creates the file when it does not
    exist).
  - `find` + `replace` - a targeted in-place edit. `find` must match exactly
    once, or pass `replaceAll: true`; a missing or ambiguous match returns a
    helpful error instead of guessing.
  - `expectedSha256` or `expectedMtime` refuses stale edits.
## Compared with the Next.js MCP server

Astro has an official MCP server too, which searches the Astro docs. Next.js 16's
server exposes the running dev server and the docs; Krate's is built on the
compiler, so it can inspect pages, hydration and bundles and make undoable edits,
and most of its tools work without a dev server.

Next.js 16 serves an MCP endpoint at `/_next/mcp` from its dev server, and the
`next-devtools-mcp` package connects an agent to it. The table lists every tool
of both (checked against the
[Next.js guide](https://nextjs.org/docs/app/guides/mcp) and the
[`next-devtools-mcp` README](https://github.com/vercel/next-devtools-mcp)) and
the Krate tool that covers it. For how much each setup helps coding agents in
practice, see the [Agent eval](/docs/guides/agent-eval/): the same 30 tasks, each
framework with its own agent setup.

| Next.js | What it does | Krate |
|---------|--------------|-------|
| `get_errors` | Build, runtime and config errors from the dev server | `get_errors` (also server-log errors, KR codes and hints) |
| `get_logs` | Path to the dev log file | `get_logs` returns the lines, filtered and redacted, instead of a path |
| `get_page_metadata` | Render contributions of a page open in a browser | `get_page_metadata`, `explain_page` (no browser session needed) |
| `get_project_metadata` | Project path and dev server URL | `get_project_metadata` (relative paths; versions, routes, build state, policy) |
| `get_routes` | Routes grouped by router | `list_routes`, `list_api_routes`, `list_middleware` |
| `get_server_action_by_id` | Action id to file and export | `get_server_action_by_id`, `list_actions` |
| `get_compilation_issues` | Compilation issues for all routes (Turbopack only) | `get_diagnostics`, `build`, `typecheck` (any build) |
| `compile_route` | Compile one route without a request | `build`, `get_errors` (the dev server rebuilds on save) |
| `get_request_insights` | Request timelines and cache behaviour (experimental) | `get_logs` for requests and errors; no request recorder yet |
| `nextjs_index` | Discover running dev servers and their tools | `dev_server_status`, `tools/list` |
| `nextjs_call` | Call a runtime tool on a dev server | Not needed: the tools are first-class |
| `nextjs_docs` | Points at the docs in `node_modules` | `search_docs` and `krate://docs/{slug}` run the search and return the text; `@krate/docs` ships the pages for agents without MCP |
| `browser_eval` | Points at the `agent-browser` CLI | `browser_eval` and `page_check` run the browser (Playwright) |
| `init`, `upgrade_nextjs_16`, `enable_cache_components` (removed in 0.4.0) | Setup and upgrade prompts, now skills | `upgrade`, `migrate_nextjs`, and the `upgrade-krate` and `migrate-from-nextjs` prompts |

What Krate adds that Next.js does not offer:

- **Edits with a safety net**: `edit_file`, `apply_patch`, `batch_edit` and the
  rest are dry-run by default, policy-checked, transactional and reversible with
  `undo`; Next.js has no write tools.
- **Why, not just what**: `explain_page`, `why_hydrated`, `why_in_bundle` and
  `list_islands` answer why a page is dynamic or interactive and which import
  pulled a package in, with `file:line` evidence, because the compiler owns the
  tier and hydration rules.
- **Project truth**: `get_config` with sources, `env_check` without values,
  `bundle_report` against budgets, `compat_check`, `list_collections`.
- **Quality and migration**: `audit_page`, `explain_diagnostic` for every KR code,
  `typecheck`, `upgrade`, `migrate_nextjs`.
- **A server that works without a running app**: most tools answer from sources
  and the build output; the live tools say when they fall back to a build.
- **Policy and audit**: every call is rate limited over HTTP, redacted and written
  to the audit log, and tools that run project code are opt-in per `allowTasks`.

## Prompts

Prompts package recurring workflows so agents reach for the right tools:

- `add-page` - create a page the Krate way: match house style first, then
  `create_page` with the chosen template, and confirm via `build`/`check`.
- `publish-content` - author a new entry into a typed content collection via
  `create_content` (schema-validated) and wire it into a page.
- `fix-checks` - run the quality gates, then fix the worst findings with
  `apply_fix` or `apply_patch`.
- `repair-diagnostics` - diagnose build/check failures, apply safe codemods
  first (`apply_safe_fixes`, filtered by the diagnostics' codes), then minimal
  manual repairs, and verify with `get_diagnostics` and `run_task`.
- `refactor` - map references and impact, propose a multi-file diff, then apply
  it and verify.
- `audit-dependencies` - report unused or risky dependencies without changing
  files.
- `scaffold-component` - create a component that matches nearby house style.
- `explore` - summarize the project from routes, config, and outstanding checks.
- `debug-running-app` - start or find the dev server, read `get_errors` and
  `get_logs`, explain each KR code, repair, and confirm clean.
- `diagnose-page` - `explain_page`, `why_hydrated`, `why_in_bundle` and
  `audit_page` for one route, then the smallest changes as a dry-run diff.
- `upgrade-krate` - the guided 0.4 to 0.5 upgrade with `upgrade`, safe codemods
  first.
- `migrate-from-nextjs` - plan with `migrate_nextjs`, check packages with
  `compat_check`, verify after the CLI apply.
- `performance-review` - `bundle_report`, `list_islands` and per-route
  explanations, ranked fixes, no edits.

## Protocol

- **Structured results**: tools that return JSON also include
  `structuredContent`, so clients can consume diagnostics and listings without
  parsing the text block.
- **HTTP transport**: `krate mcp --http` exposes Streamable HTTP at `/mcp`
  (POST requests, GET SSE). Authentication is bearer-token based; `/healthz`
  and `/metrics` provide liveness and Prometheus observability.
- **Progress**: requests with `_meta.progressToken` receive
  `notifications/progress` during build, check, diagnostics, and search.
- **Pagination**: `list_files`, `search_project`, `workspace_symbols`,
  `list_changes`, `get_history`, and every list from the live-app, page,
  project and quality tools (`get_errors`, `list_api_routes`, `list_actions`,
  `list_islands`, `bundle_report`, `audit_page`, `get_config`, ...) return
  `nextCursor` when more results exist. Text-returning tools (`get_logs`,
  `get_rendered_html`) are bounded by `lines` and `maxBytes` and report
  `truncated` or `nextOffset`.
- **Subscriptions**: clients can `resources/subscribe` and
  `resources/unsubscribe`; write transactions emit
  `notifications/resources/updated` for manifest, routes, graph, and content.
- **Version negotiation**: `initialize` handles `protocolVersion` negotiation,
  supporting `2024-11-05` through `2025-11-25`.
- **Cancellation**: `notifications/cancelled` aborts a pending request; the
  server responds with error code `-32800` (Request Cancelled) when appropriate.
  Long-running `build`/`check` calls observe the cancellation context.
- **Instructions**: `initialize` includes agent-facing instructions that
  describe the tool set, the dry-run convention, and Krate's pages/layout/
  content conventions.
- **Notifications** (`notifications/initialized`, `exit`) never produce a
  response.

## Example session: debugging a running app

1. `dev_server_status` - nothing running, so `dev_server { action: "start" }`
   (dry-run), then again with `"apply": true`.
2. `get_errors` - `KR7115` in `src/pages/pricing.tsx:12:1`; `explain_diagnostic
   { code: "KR7115" }` explains the decorator rule.
3. `edit_file` the fix (dry-run diff, then `apply`), wait for the rebuild, and
   `get_errors` again: `buildOk: true`.
4. `why_hydrated { route: "/pricing" }` shows the page still ships 48 KB of
   JavaScript because of one `useState`; move it into a small client component
   and `explain_page` shows the new total.

## Example session: adding a page

An agent asked to add a pricing page can:

1. `list_routes` - see existing routes and their source files.
2. `read_page` on a similar page (`format: "source"`) - learn component and
   styling conventions.
3. `create_page { route: "/pricing" }` - receive a diff.
4. You approve, then the agent calls it again with `"apply": true`.
5. `build` - surface diagnostics in the same turn.
6. `check` - fix any accessibility or SEO findings with `edit_file`.

Because the server holds the compiler in-process, each step is fast and the
agent never has to invoke a shell.

For how the server is implemented (no SDK dependency, stdout discipline, path
anchoring), see
[Contributing -> Architecture](/docs/contributing/architecture/#mcp-server).