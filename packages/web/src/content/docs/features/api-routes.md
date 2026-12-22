---
title: API Routes
description: TypeScript, Go and Rust API endpoints under /api.
order: 5
badge:
  text: New
  variant: new
---

# API Routes

API routes live in `src/api/` and can be written in **TypeScript/JavaScript**,
**Go** or [**Rust**](/docs/features/rust-api-routes/). They compile into the same
`/api/*` namespace and can be mixed per route. When a `.go` and a `.ts`/`.js` file map to the same `/api` path, the
compiled Go route takes precedence. A `.rs` file at the path of another file is
an error.

Route mapping follows the page convention:

| File | Route |
|------|-------|
| `src/api/hello.ts` | `/api/hello` |
| `src/api/users/index.go` | `/api/users` |
| `src/api/users/[id].go` | `/api/users/{id}` |
| `src/api/quotes/[id].rs` | `/api/quotes/[id]` |

## JS/TS routes

JS/TS routes are compiled and served by the **embedded QuickJS runtime** by
default (no Node.js process) or by a Node/Bun/Deno sidecar when configured.

A route file can be `.ts`, `.js`, `.tsx` or `.jsx`. JSX in a route builds the
server element tree, the one `renderToString` from `@krate/runtime/server` and
`ImageResponse` from `@krate/runtime/og` take, so an Open Graph image route can
be written as `src/api/og.tsx`.

Each route is compiled twice: a self-contained IIFE bundle for the embedded
runtime and an ESM output for the Node sidecar. Routes that import a Node
built-in or a native module that cannot be bundled are marked **Node-only** and
transparently forwarded to the sidecar. Packages with a native `.node` addon
(`@napi-rs/canvas`, `sharp`) are detected and stay in `node_modules`; list other
packages that must not be bundled in
[`serverExternalPackages`](/docs/reference/config/#server-packages-traced-files-and-env-directory).
The embedded runtime cannot load a native addon at all, so such a route always
runs on the Node sidecar. Middleware on the Node runtime
(`ssr.middlewareRuntime: "node"`) keeps the same packages external, so it can
import one too, for example to warm a cache when the server starts; on the
embedded runtime it cannot (call the addon from an API route).

A route is also Node-only when anything it bundles, its own file or a helper it
imports, uses a global the embedded runtime lacks without a feature check:
`Buffer`, `__dirname`, `__filename`, `process.cwd()`, `process.nextTick`, and the
other [not-supported APIs](/docs/reference/api-runtime-compat/). With `ssr.apiRuntime`
unset the build moves such a route to the Node sidecar by itself and prints one line
naming the first use (`api/embed.ts -> Node (Buffer at src/server/embed.ts:2)`);
a use guarded by `typeof Buffer !== "undefined"` keeps the route embedded. Two
overrides:

- `export const runtime = "nodejs"` in a route always serves it from Node;
  `export const runtime = "edge"` keeps it on the embedded runtime, and then an
  unguarded use of an unsupported global in its own files is a [`KR7160`](/docs/reference/diagnostics/#kr7160) build error.
- `ssr.apiRuntime: "quickjs"` asks for the embedded runtime for every route that does
  not export `runtime = "nodejs"`; such a use is a `KR7160` error there too, because
  the route would fail at run time.

### Runtime model and performance

- The embedded runtime keeps a **pool of long-lived VMs** (`ssr.apiWorkers`,
  default `1`). Each worker loads a route module once and reuses it,
  so a request is a single handler call rather than a fresh VM plus a full
  re-evaluation. With the default single worker, requests run one at a time; set
  `ssr.apiWorkers` above 1 to run them in parallel (the embedded VM's allocator is
  serialized process-wide, so this helps handlers that wait on I/O, not CPU-bound ones).
  During a production `krate build` targeting `docker` (or when `ssr.apiWorkers` or
  `ssr.nodeWorkers` is set above 1), when `ssr.apiRuntime` is unset, at least one
  route stays on the embedded runtime, and `node` or `bun` is on `PATH`, the build
  prints a one-time [`KR7161`](/docs/reference/diagnostics/#kr7161) hint recommending
  `ssr.apiRuntime: "node"` (or `"bun"`) for higher throughput; set
  `ssr.apiRuntime: "quickjs"` to keep the embedded runtime and silence it.
- Give a waiting route its own pool with `ssr.apiRouteWorkers`. For example,
  `ssr: { apiRouteWorkers: { "stream.js": 5 } }` lets five streams wait
  concurrently while other routes keep their default worker. Use the compiled
  `file` name from `.krate/api-routes.json`. All parameter values for a
  dynamic route share its pool. Each worker loads a separate module instance,
  so keep shared counters or transactions in external storage. Development,
  isolation mode and sidecar routes ignore this setting.
- **Module state persists per worker across requests** (the same semantics as
  Node/Next: a module's top-level state survives between requests). Set
  `ssr.apiIsolation: true` to run every request in a fresh VM instead.
- The Node sidecar is one process by default (`ssr.nodeWorkers` forks a
  `node:cluster` of more), and imports each route once (module cache) in
  production. In a production build the routes share the app modules they
  import: a module (and its module-level state, such as a database pool) has
  one instance per process, not one per route.
- Set `ssr.apiRuntime: "bun"` to run the JS/TS routes in a **Bun sidecar** using
  `Bun.serve` (no Node `http` stack, no cluster shim) - the fastest of the
  sidecar options. `ssr.apiRuntime: "node"` (or `"deno"`) uses the Node `http`
  sidecar instead. The top-level `runtime: "bun"` selects the same Bun server
  when no explicit `apiRuntime` is set. A route is bundled only for the
  runtime that serves it (plus Node for a Node-only route under the embedded
  runtime), so rebuild after changing `apiRuntime`.
- Go API routes (`src/api/*.go`) remain the fastest option; the sidecar binary
  is a compiled Go server.

### Native TypeScript routes with scriptc (experimental)

`ssr.apiRuntime: "scriptc"` compiles the TypeScript routes that
[scriptc](https://scriptc.dev) accepts into one native executable at
`krate build`. `krate serve` starts that executable next to the host and sends
the compiled routes to it; every other route runs where it ran before. It is
experimental and production only: scriptc compiles a subset of TypeScript, and
the support is tied to the scriptc version you install.

```typescript
export default {
  ssr: { apiRuntime: "scriptc" },
};
```

What you need at build time: `scriptc` on `PATH` (`npm install -g scriptc`, which
needs Node 24 or later to run) and the linker it uses, `clang` on macOS and glibc
Linux (or `zig`; set `SCRIPTC_LINKER` to use another). Nothing is needed to run
the build output beyond the executable the build wrote. A missing tool fails the
build with [`KR7236`](/docs/reference/diagnostics/#kr7236) and says what to
install, unless no route can be compiled.

How routes are chosen:

- The build compiles the **original route sources** (`src/api/**/*.ts`), not the
  bundles, so scriptc sees your types and runs typed code on its fast path.
  It generates `.krate/api-scriptc/main.ts` (named imports of each route's
  `GET`, `POST`, ... exports and a small `node:http` server) and compiles it
  to `.krate/api-scriptc-server`.
- Each route is first checked with `scriptc coverage --fail-on=blockers`. A route
  with a blocker is not compiled: it keeps its embedded-runtime bundle and runs
  on QuickJS, and the build prints a [`KR7238`](/docs/reference/diagnostics/#kr7238)
  warning at the line scriptc rejects, with its hint. Set `ssr.scriptcStrict: true` to make
  each of those an error instead.
- A route also stays off scriptc, with the reason in the warning, when it has a
  default export or `export *` (scriptc rejects default exports), exports no
  HTTP method by name, or is Node-only (it imports a native addon or a Node
  built-in the embedded runtime cannot run). Node-only routes keep going to the
  Node sidecar.
- `.krate/api-scriptc.json`, next to `api-routes.json`, records the runtime of
  every route (`scriptc`, `quickjs` or `node`) and the reason for each fallback.

How the executable behaves: it answers only the Krate host (the per-process
secret, as the Node sidecar does), so middleware, CSRF, body limits and route
budgets (`maxDuration`, answered `504`) still apply in front of it. It returns
`405` with `Allow`, an automatic `OPTIONS` answer, `HEAD` from `GET`, `500` with
no error detail for a thrown error, a `Content-Length` for a complete body and
streams other bodies as they are produced. `krate serve` restarts it if it exits
and stops it on shutdown.

Limits to know about:

- `krate dev` never compiles: it runs every route on the embedded QuickJS runtime
  (and says so once), so a route can pass in dev and fall back in the build. Run
  `krate build` to see the warnings.
- The compiled server does not provide `request.cookies`, `request.nextUrl`,
  `after()`, `revalidatePath()`, `revalidateTag()` or the request-store helpers
  (`cookies()`, `headers()`, `draftMode()`), and a route cannot import `@krate/*`
  or `next/*` modules. The build finds these before compiling: a route that
  uses one, or imports a local module under the project root that does,
  is not compiled. It falls back to the embedded runtime with a
  [`KR7238`](/docs/reference/diagnostics/#kr7238) warning at the file and line of
  the use (an error with `ssr.scriptcStrict`). The check is by name, so it can
  report a local function that happens to be called `headers`; rename it or
  keep the route on the default runtime. `request.signal` works: it aborts
  when the client disconnects. The list shrinks as the server gains features.
- Dynamic route params are passed as a plain object, as for the other runtimes.
  There is no `eval`, `new Function`, `vm` or dynamic `import()`.
- Routes are compiled together: one coverage-clean entry is built, so a scriptc
  version that rejects the generated server (not your code) fails the build with
  [`KR7237`](/docs/reference/diagnostics/#kr7237) rather than falling back.
- The executable is built for the machine that runs `krate build`. Build on the
  platform you deploy to.

To check a route by hand, run scriptc on the entry the build generated:
`scriptc coverage .krate/api-scriptc/main.ts --fail-on=blockers`, or compile
one route's handlers into a scratch entry the same way.

### Web APIs in the embedded runtime

Route handlers receive a standard Web `Request` and return a `Response`; the
embedded runtime implements the platform APIs they usually need, and behaves
like the Node sidecar for them (the same route code is compared against both
in the test suite):

- `Request`, `Response` (`json`, `redirect`, `error`, body streams), `Headers`
  (case-insensitive, iterable, `getSetCookie()`), `FormData` (urlencoded and
  multipart bodies), `Blob`/`File`, `URL`/`URLSearchParams` (spec parsing; an
  invalid URL throws), `AbortController`/`AbortSignal`, `ReadableStream`.
- `request.json()`, `.text()`, `.formData()`, `.arrayBuffer()` and `.blob()`
  return promises, so `await req.json().catch(() => null)` works.
  `request.cookies` (`get`, `getAll`, `has`, read-only, each cookie a `{ name, value }`) and
  `request.nextUrl` (a `URL` with `basePath` and `clone()`) are available as in Next.js. A
  cookie value is unquoted and percent-decoded, the same in pages, routes and middleware, so
  `cookies().set("ui", "mode=light&nav=open")` reads back as `mode=light&nav=open`.
- `TextEncoder`/`TextDecoder` (UTF-8), `atob`/`btoa`, `structuredClone`,
  `queueMicrotask`, `performance.now()`, real `setTimeout`/`setInterval`
  (handlers can `await new Promise((r) => setTimeout(r, 100))`), `fetch`, and
  `crypto.getRandomValues` / `randomUUID` / `subtle.digest` / HMAC
  `subtle.importKey`, `sign`, `verify` and raw `exportKey`, and PBKDF2
  `subtle.deriveBits` / `deriveKey` (to an HMAC key) for password hashing.

Anything the embedded runtime does not implement (for example `TransformStream`,
`WritableStream`, `WebSocket`, `Buffer`, AES in `crypto.subtle`) throws a
`NotSupportedError` naming the API and suggesting `ssr.apiRuntime: "node"`, and
the error is logged. The build reports the same APIs ahead of time: when a route
is built for the embedded runtime, each unsupported global it (or a dependency
it bundles) uses is reported with the file, line, column and an alternative: as a
[`KR7160`](/docs/reference/diagnostics/#kr7160) warning for a use the build cannot move to Node, and as an error
when the embedded runtime was requested explicitly (see above). The full list, with what is
partial and the tests behind each entry, is in the
[API runtime compatibility](/docs/reference/api-runtime-compat/) reference,
generated from the ledger the compiler checks against.
A handler that stays pending longer than 30 seconds (`KRATE_API_TIMEOUT`) is
answered with 504 (see [Timeouts](#timeouts)). Request and response bodies, binary included, are copied into and out
of the VM as raw bytes, so a megabyte body costs about a millisecond each way.
While a handler holds a body, the VM's memory limit (`KRATE_JS_MEMORY_MB`,
default 32) grows by twice the body length when it is read as bytes or form
data and five times when it is read as text or JSON; a handler that loops over
a large body byte by byte in JavaScript is still much slower than on Node.

### Methods, errors and streaming

- Exporting only some methods returns `405` with an `Allow` header for the
  rest; `HEAD` is served from `GET` (headers only), and `OPTIONS` is answered
  automatically with `Allow`. A default export handles every method.
- A handler that throws is logged (route, status, message, and the stack in
  `krate dev`). In production the response body is the generic
  `{"error":"Internal Server Error"}`; `krate dev` includes the message.
- `/api` requests appear in the access log, and middleware (see
  [Middleware](/docs/features/middleware/)) runs in front of them.
- A `Response` with a `ReadableStream` body streams to the client as it is
  produced (Server-Sent Events work on the QuickJS and Node runtimes); streaming
  responses extend the server write deadline.
- Several `Set-Cookie` headers on one response are all delivered.

### Modern pattern (recommended): named method exports

```typescript
// src/api/users.ts
export async function GET(request: Request) {
  const users = await db.getUsers();
  return Response.json(users);
}

export async function POST(request: Request) {
  const body = await request.json();
  const user = await db.createUser(body);
  return Response.json(user, { status: 201 });
}
```

A route file also receives the dynamic route segments as a second argument,
matching Next.js route handlers:

```typescript
// src/api/users/[id].ts
export async function GET(request: Request, context: { params: { id: string } }) {
  return Response.json({ id: context.params.id });
}
```

`[...slug]` and optional `[[...slug]]` segments are passed as slash-joined
strings. A default export with two parameters keeps the Node-style
`(req, res)` signature.

### Legacy pattern: default export

```typescript
// src/api/legacy.ts
export default function handler(req, res) {
  res.json({ message: 'legacy pattern' });
}
```

The handler gets the Next.js Pages Router helpers on the embedded runtime and
on the Node and Bun sidecars alike:

- `req.query`: the search parameters plus the dynamic route segments
  (`src/api/items/[id].ts` gives `{ id: '42', y: '2' }` for `/api/items/42?y=2`).
  A repeated key and a catch-all segment are arrays.
- `req.cookies`: the request cookies as an object.
- `req.body`: parsed by content type: JSON (`{}` when empty) and
  `application/x-www-form-urlencoded` become objects, anything else is the
  text. An invalid JSON body is answered `400`, and a body over the limit
  (1 MB by default) `413`.
- `res.status(code)`, `res.json(value)`, `res.send(value)` and
  `res.redirect([status,] url)` (307 by default).

`export const config = { api: { bodyParser: false } }` leaves `req.body`
unset so the handler reads the raw body as a stream (`req.on('data')`), and
`{ api: { bodyParser: { sizeLimit: '4mb' } } }` raises the limit.

## Build-time (static) route handlers

A GET-only route handler can run at build time and write its response directly
to `dist/` as static files, so static hosts serve it with no runtime sidecar:

- **Under `src/pages/`:** a `route.ts`, `route.tsx`, `route.js` or `route.jsx`
  file maps directly to its public URL (route groups stripped), matching Next.js
  App Router route handlers alongside metadata routes. For example,
  `src/pages/llms.txt/route.ts` writes `dist/llms.txt`, and
  `src/pages/cards/[...slug]/route.tsx` writes `dist/cards/<slug>` for each
  entry returned by `generateStaticParams()`.
- **Under `src/api/`:** any JS/TS route in `src/api/**` runs at build time when
  the project sets `output: "static"`, or when the route exports
  `export const dynamic = "force-static"`, or when it exports
  `generateStaticParams` (without `dynamic = "force-dynamic"`). Request-time API
  routes without those markers stay unchanged.

Static route handlers support:

- **Dynamic segments with `generateStaticParams`:** `[slug]`, `[...slug]` and
  optional `[[...slug]]` segments are expanded from `generateStaticParams()` and
  passed via `context.params` (which can be read directly or awaited).
- **`ImageResponse`:** a `.tsx` handler returning `new ImageResponse(...)` from
  `@krate/runtime/og` is drawn in pure Go at build time into PNG files.
- **Extensionless `Content-Type` headers and directory collisions:** when an
  output URL has no file extension (such as `/cards/intro` returning `image/png`
  or `/notes/intro` returning `text/markdown; charset=utf-8`), Krate records the
  `Content-Type` in `dist/.krate/static-routes.json` so `krate serve` sends it
  and static deploy adapters (`cloudflare`, `netlify`, `vercel`) emit matching
  `Content-Type` rules in `_headers` / `vercel.json`. If a route URL is also a
  parent directory of child outputs (for example `[[...slug]]` producing both
  `/notes` and `/notes/intro`), the parent is written to `notes/index.<ext>`
  with a `200` rewrite from `/notes` in `krate serve`, `_redirects`, and
  `vercel.json`.

A route in `src/api/` that exports `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS`
is never prerendered, even with `dynamic = "force-static"`: Next.js skips static
generation for the whole route module, and so does Krate. Every method of that
file, `GET` included, runs at request time on the API sidecar, so a handler
exported as both `GET` and `POST` that reads `await req.json()` builds fine. Only
a route that exports just `GET` (and `HEAD`) is baked at build time.

Under `output: "static"` and in `src/pages/**/route.ts`, non-GET exports
(`POST`, `PUT`, `PATCH`, `DELETE`, `default`), `export const
dynamic = "force-dynamic"`, missing `generateStaticParams` on a dynamic route,
or reading request-only APIs (`headers()`, `cookies()`, `request.headers`,
`request.cookies`, `request.nextUrl.searchParams`, or `new URL(request.url).searchParams`)
fail the build with [`KR7135`](/docs/reference/diagnostics/#kr7135).

## Timeouts

A JS/TS route has 30 seconds to return its `Response`. A handler that has not
returned by then is answered with `504 Gateway Timeout` and the body
`{"error":"Gateway Timeout"}`, and the work is aborted where it can be:
`request.signal` aborts at the deadline, so pass it to `fetch` and other
cancellable calls. Streaming responses are not cut once the headers are sent;
the embedded runtime still applies the budget to each chunk, and a stream that
is silent for that long ends.

Raise the limit for one route with a `maxDuration` export, in seconds, the same
export Next.js route handlers use:

```ts
// src/api/export.ts
export const maxDuration = 120;

export async function GET(request: Request) {
  const rows = await buildExport({ signal: request.signal });
  return new Response(rows, { headers: { "Content-Type": "text/csv" } });
}
```

Krate reads the value when it builds the route, so it must be a constant
positive whole number of seconds (`60` or `5 * 60`, at most 3600). Anything else
(a variable, `0`, `1.5`) is ignored with a [`KR8601`](/docs/reference/diagnostics/#kr8601)
warning and the route keeps the default. A route without `maxDuration` uses
`KRATE_API_TIMEOUT` (a Go duration such as `45s`, default `30s`), which is also
the default for routes that do not set one.

How each target applies it:

| Target | Behavior |
|--------|----------|
| `krate dev`, `krate start`, Docker | The embedded runtime, the Node/Bun/Deno sidecar and the proxy in front of it all use the route's value, so a long route is not cut at 30 seconds anywhere on the path. |
| `krate deploy --target node` | The portable server answers 504 and aborts `request.signal` at the deadline of routes that set `maxDuration`. Routes without it have no limit. |
| `vercel` | One function serves every route, so the longest `maxDuration` in the project becomes the function's `maxDuration` in `.vc-config.json` (it also applies to pages rendered by that function). Vercel caps it by plan. |
| `netlify` | The handler enforces `maxDuration`, but Netlify limits function run time by plan and the project cannot configure it, so the deploy prints a warning: Netlify may stop the function sooner. |
| `cloudflare` | The handler enforces `maxDuration`; Workers set no wall-clock limit while the client stays connected. |

Legacy `(req, res)` default-export handlers are not time-limited by `maxDuration`.

## After the response

`after(task)` from `@krate/runtime/server` mirrors `after()` in `next/server`:
it schedules work, a function or a promise, to run once the response has been
sent, for logging, analytics or warming a cache. Tasks run in registration
order, a task that throws is logged and does not stop the next one, and
`revalidatePath`/`revalidateTag` calls made inside a task are applied when the
tasks finish.

```ts
import { after } from "@krate/runtime/server";

export async function POST(request: Request) {
  const body = await request.json();
  after(async () => {
    await fetch("https://metrics.example.com/events", { method: "POST", body: JSON.stringify(body) });
  });
  return Response.json({ ok: true });
}
```

On the Node, Bun and Deno sidecars and in the portable serverless handler the
tasks start after the handler has returned its response (the serverless handler
passes them to the platform's `waitUntil`; on Cloudflare that is the Worker's
`ctx.waitUntil`, also for `after()` called while a page renders or in middleware).
The embedded QuickJS runtime has no
request-scoped store: there `after()` runs the task on the next microtask turn,
which is right after the handler settles but may be cut short when the response
finishes the request. Use the Node runtime (`ssr.apiRuntime: "node"`) for work
that must complete.

## Go routes

Go routes (`src/api/*.go`) are compiled into a dedicated Go sidecar binary
(`.krate/goapi-server[.exe]`) for maximum performance and true concurrency. The
main server reaches it over an **AF_UNIX socket** (in `.krate/run/`)
rather than a loopback port, so no port is consumed and the hop skips the TCP
stack; it falls back to a loopback port only if the socket cannot be created.

### Quick start (Go routes)

1. **Install the Go toolchain** (1.21+) and make sure `go` is on `PATH`. Go
   routes are compiled with `go build` at build time.
2. **Add a file** under `src/api` (the default `go.apiDirs`). No config is
   required for the default layout; add the [`go` block](/docs/reference/config/#go-components--api-routes)
   only to change paths or pull in third-party modules.
3. **Set up editor intellisense** (optional but recommended):

   ```sh
   krate go:init
   ```

   This writes a `go.mod` + `go.work`, vendors the helper module under
   `.krate/goext`, and adds `.krate/types` to your `tsconfig.json` so
   `goimports`/gopls resolve the `goext/runtime` import.

4. Run `krate dev` and hit the route.

```go
// src/api/hello.go - GET /api/hello
package api

import (
	"net/http"

	runtime "github.com/kratejs/krate/packages/compiler/goext/runtime"
)

func GET(w http.ResponseWriter, r *http.Request) {
	runtime.WriteJSON(w, 200, map[string]interface{}{"hello": "world"})
}
```

Each file defines a `Handler(w, r)` function for all methods, and/or named
`GET`/`POST`/`PUT`/`DELETE`/`PATCH`/`OPTIONS`/`HEAD` functions for per-method
dispatch. Dynamic segments use `[param]` file names and are read with
`r.PathValue("param")`:

```go
// src/api/users/[id].go - all methods on /api/users/{id}
func Handler(w http.ResponseWriter, r *http.Request) {
	runtime.WriteJSON(w, 200, map[string]interface{}{"id": r.PathValue("id")})
}
```

Go routes require the Go toolchain at build time.

The helper packages live at real import paths
(`github.com/kratejs/krate/packages/compiler/goext/runtime` and
`.../goext/krate`) so `goimports`/gopls provide intellisense. Run `krate go:init`
once to write a project `go.mod` + `go.work` and vendor the helper module under
`.krate/goext`, so the imports also resolve offline at build time. `krate doctor`
reports whether the setup is complete.

### Packages, helpers, and dependencies

The `src/api` tree is preserved when it is compiled: a file that defines no
handler is treated as a **helper** and keeps its package clause, so sibling and
internal packages stay importable at `krate-goapi/routes/<dir>`:

```go
// src/api/lib/util.go
package lib

func Message() string { return "hi" }

// src/api/hello.go
package api

import (
	"net/http"

	"krate-goapi/routes/lib"
	runtime "github.com/kratejs/krate/packages/compiler/goext/runtime"
)

func GET(w http.ResponseWriter, r *http.Request) {
	runtime.WriteJSON(w, 200, map[string]interface{}{"msg": lib.Message()})
}
```

Third-party modules are declared under `go` (or via a project-root `go.mod`,
which is merged - its `require`/`replace`/`exclude` directives are copied and
relative `replace` paths rebased):

```typescript
// krate.config.ts
go: {
  deps: [{ path: "github.com/google/uuid", version: "v1.6.0" }],
  replaces: [{ from: "example.com/local", to: "../local" }],
},
```

A `src/api/go.mod` (with an optional `go.sum`) is used verbatim for full
control. The compiled sidecar binary is cached by the content of `src/api` and
the module config, so unchanged routes skip `go build`. See
[Config Reference](/docs/reference/config/#go-components--api-routes).

## Custom API sidecar

You can run your own HTTP service (any language) and let Krate forward `/api/*`
to it. Krate forwards the request first; if your service returns `404`, the
request falls through to Krate's built-in Go/TS/QuickJS routes, and finally to a
`404` if nothing matches. Because the sidecar sees the full path, it can own
dynamic routes itself (`/api/users/123`, `/api/blog/2024/hello`) with no route
declaration:

```typescript
// krate.config.ts
export default defineConfig({
  api: {
    sidecar: {
      // Supervised: Krate starts/stops the process and restarts it if it exits.
      command: "node",
      args: ["server.js"],
      port: 8080,
      // ...or attach to an already-running service:
      // target: "http://127.0.0.1:8080",
    },
  },
});
```

The sidecar process receives `PORT` and `KRATE_API_SIDECAR_PORT` in its
environment. Set `prefix` (default `/api`) to give the sidecar a different
subtree. See [Config Reference](/docs/reference/config/#api-sidecar).
