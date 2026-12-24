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

`krate build` bundles each route, and the server runs it in one of two ways:

- **Node** (the default): a Node process next to the server, or Bun or Deno
  (`ssr.ssrRuntime`). Every package works.
- **Opon** (`ssr.apiRuntime: "opon"`): Krate's own JavaScript engine, inside the
  server's process. No Node, Bun or Deno has to be installed where the site runs,
  and no request takes the way to another process and back.

A route file can be `.ts`, `.js`, `.tsx` or `.jsx`. JSX in a route builds the
server element tree, the one `renderToString` from `@krate/runtime/server` and
`ImageResponse` from `@krate/runtime/og` take, so an Open Graph image route can
be written as `src/api/og.tsx`.

### Running routes inside the server (Opon)

```typescript
// krate.config.ts
export default defineConfig({
  ssr: {
    apiRuntime: "opon",        // API routes
    middlewareRuntime: "opon", // src/middleware.ts
    ssrRuntime: "opon",        // pages rendered per request, server actions
  },
});
```

Each setting is on its own; what you leave out stays on Node. `krate dev`,
`krate serve` and `krate start` all follow them. `"quickjs"` is the old name of
`"opon"` and means the same. The build decides where a route runs, so build again
after a change.

A route, a page, the middleware or a `"use server"` module that needs Node keeps it
with one line:

```typescript
export const runtime = "nodejs";
```

The Node process then starts for that code only. When nothing asks for it, none
starts.

**What the build refuses.** A route on Opon has its packages in its bundle; nothing is
loaded from `node_modules` at run time. Code the engine cannot run is a
[`KR7160`](/docs/reference/diagnostics/#kr7160) build error with the file and the line:

- an import of a Node built-in it does not have (`node:fs`, `node:net`,
  `node:http`, `node:child_process` and others), or of a name it does not have
  from one that it does (`scryptSync` of `node:crypto`),
- a package with a native addon, and packages in
  [`serverExternalPackages`](/docs/reference/config/#server-packages-traced-files-and-env-directory),
- `Intl`, `WebAssembly`, `WebSocket`, `Worker` and a few other globals in your own
  code (in a page, only a warning for `Intl`: pages have code for the browser too),
- decorators, unless your `tsconfig.json` has `experimentalDecorators`, with which
  the build compiles them away.

Database drivers that open sockets (`pg`, `mysql2`, `ioredis`) are among them: use a
driver that talks HTTP, or keep the route on Node. A package that imports a Node
built-in with `import()`, for when it is there, gets a warning, and the import fails if
it runs.

**What there is.** `Request`, `Response`, `Headers`, `FormData`, `Blob`, `File`, `URL`,
streams with `tee`, pipes and `TransformStream`, `AbortController`, timers, `fetch`,
`structuredClone`, `TextEncoder` and `TextDecoder`, Web Crypto (digests, HMAC, PBKDF2,
HKDF, AES-GCM, and signatures with RSA, ECDSA and Ed25519 keys), `Buffer`, and these
modules of Node, in their common parts: `assert`, `async_hooks` (`AsyncLocalStorage`),
`buffer`, `crypto`, `events`, `module`, `path`, `perf_hooks`, `process`, `querystring`,
`string_decoder`, `timers`, `url` and `util`. The
[compatibility page](/docs/reference/api-runtime-compat/#on-the-server) has the details.

**What is different from Node.**

- There is no `Intl`, so `toLocaleString()` and the like ignore the locale: `1234.5`
  stays `1234.5`. The build warns where you call them.
- Module state is per engine, see below. In Node it is per process.
- A `throw` nobody catches, or a rejected promise nobody handles, is logged. It does
  not end the server.
- `console` prints objects as JSON.
- No file can be read and no process started. `fetch` reaches whatever it does in Node.
- `process.env` is the same. `process.versions.node` is not there, by which packages
  tell that this is not Node.
- `cache.adapter` (a shared data cache) needs Node; the config is refused.

**Engines.** Each engine runs on a thread of its own, with modules and a heap of its
own. The server starts one. A request goes to an engine without work; when all have
some, another starts, up to a limit, and from then on they take requests in turns: while
one waits for a `fetch` or a timer, its engine goes on with another, as Node does. What
`cookies()`, `headers()` and `AsyncLocalStorage` give belongs to the request, whichever
else its engine works on. Engines that had nothing to do for 30 seconds end, but for one.

A module variable, an in-memory cache or a counter is therefore **per engine**: with more
than one, two requests may see two of them. Keep what has to be shared in a database, or
set the limit to 1. `krate dev` has one engine.

| Setting | Default | |
|---|---|---|
| `ssr.rendererWorkers`, `ssr.apiWorkers`, `ssr.nodeWorkers` | the number of CPUs, at most 8 | the most engines; the largest of the three counts |
| `KRATE_JS_ENGINES` | | the same, from the environment |
| `KRATE_JS_MEMORY_MB` | `256` | memory of each engine's heap |
| `KRATE_JS_TIMEOUT` | `10s` | how long a script may run without a pause |
| `OPON_JIT=0` | on | do not compile hot code to machine code |

A script that runs longer than `KRATE_JS_TIMEOUT` without waiting for anything, such as an
endless loop, is stopped. Its request gets a 500, as do the others its engine was working
on, and a new engine takes its place. An engine that has used up its memory is replaced as
well, once its requests are done.

**Which to choose.** Opon for sites that should be one binary, for small containers, and
for routes that answer with JSON or little HTML: there is no second process to reach. Node
for packages that need it, and for pages that render a lot of HTML per request: V8 is
faster at that.

### Running routes in Node

- The process is one by default. `ssr.nodeWorkers`, `ssr.apiWorkers` or
  `ssr.rendererWorkers` above 1 fork a `node:cluster` of that many.
- Routes share the app modules they import: a module, with its state such as a database
  pool, has one instance per process.
- Packages stay in `node_modules`, so it has to be where the server runs, native addons
  included.
- `ssr.ssrRuntime: "bun"` or `"deno"` runs the same code there.

Go API routes (`src/api/*.go`) and [Rust routes](/docs/features/rust-api-routes/) are the
fastest.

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
  where it would without scriptc, and the build prints a [`KR7238`](/docs/reference/diagnostics/#kr7238)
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

- `krate dev` never compiles: it runs every route as without scriptc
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

### The request

Route handlers receive a standard Web `Request` and return a `Response`.
`request.cookies` (`get`, `getAll`, `has`, read-only, each cookie a `{ name, value }`) and
`request.nextUrl` (a `URL` with `basePath` and `clone()`) are available as in Next.js. A
cookie value is unquoted and percent-decoded, the same in pages, routes and middleware, so
`cookies().set("ui", "mode=light&nav=open")` reads back as `mode=light&nav=open`.
`request.signal` aborts when the client goes away or the route is out of time.

A handler that stays pending longer than 30 seconds is answered with 504 (see
[Timeouts](#timeouts)).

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
  produced (Server-Sent Events work on Node and on Opon); streaming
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

On Node, on Opon and in the portable serverless handler the
tasks start after the handler has returned its response (the serverless handler
passes them to the platform's `waitUntil`; on Cloudflare that is the Worker's
`ctx.waitUntil`, also for `after()` called while a page renders or in middleware).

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
request falls through to Krate's built-in Go and TypeScript routes, and finally to a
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
