---
title: Middleware
description: Intercept requests before a page renders.
order: 10
---

# Middleware

Middleware runs **before page rendering** and can short-circuit requests with a
custom `Response` - useful for auth, geolocation, A/B testing, redirects, and
bot detection.

## File convention

Create `middleware.ts` at the project root (or in `src/`):

```typescript
// middleware.ts
export function middleware(request: Request) {
  // Return a Response to short-circuit (redirect / rewrite / custom response).
  // Return undefined / null to continue to the page handler.
  const url = new URL(request.url);
  if (url.pathname.startsWith("/admin") && !isAuthed(request)) {
    return Response.redirect(new URL("/login", request.url));
  }
}
```

The handler can be the default export instead. A file with neither is a build
error (`KR7143`), and a server running such a module answers `503` rather than
letting requests through.

| Return value | Behavior |
|--------------|----------|
| `Response` | Short-circuits - the response is served instead of the page (any status, including `200`) |
| `Response` with an `x-middleware-next: 1` header | Continues to the page handler; the response's other headers are added to the final response |
| `Response` with an `x-middleware-rewrite: /other` header | Continues, serving the page at `/other` (the browser URL does not change) |
| `undefined` / `null` | Continues to the page handler |

A pass-through response can also change the request the page, API route or
action sees, with the headers Next.js uses for
`NextResponse.next({ request: { headers } })`: `x-middleware-override-headers`
lists the request headers to keep (comma separated, all others are removed) and
`x-middleware-request-<name>` carries the value of each. Layouts read them with
`headers()`. These headers never reach the client.

Cookies set on a `NextResponse.next()` response (`response.cookies.set(...)`)
arrive as `x-middleware-set-cookie` as well as `Set-Cookie`. Krate applies them
to the request the page, API route or action sees, so `cookies()` on the same
request returns the new value, as in Next.js. No `x-middleware-*` header is
sent to the client.

Things to know about the override:

- The list is the **complete** set of request headers the page then sees. A
  list that names only the header you add drops `cookie`, `user-agent` and the
  rest, so every request looks signed out. To add a header and keep the others,
  list every header of `request.headers` too (see the second example below).
- A value for a name that is not in the list is ignored, and without
  `x-middleware-override-headers` the `x-middleware-request-*` headers do nothing.
- It applies to API routes (`/api/*`) and server actions as well as pages.
- A listed header replaces the one the client sent, so a header you set from the
  URL or a verified cookie cannot be spoofed by the client. `host` cannot be
  overridden; use another name (`x-site-host`).
- Krate has no `NextResponse` class of its own. When you migrate from Next.js,
  `krate migrate` keeps your `NextResponse.next({ request: { headers } })` calls
  working through a small shim that produces exactly these headers.

```typescript
export function middleware(request: Request) {
  const url = new URL(request.url);
  return new Response(null, {
    headers: {
      "x-middleware-next": "1",
      "x-middleware-override-headers": "cookie,x-site-url",
      "x-middleware-request-cookie": request.headers.get("cookie") ?? "",
      "x-middleware-request-x-site-url": url.pathname + url.search,
    },
  });
}
```

To add a header and keep every header the client sent, list them all:

```typescript
export function middleware(request: Request) {
  const names = [...request.headers.keys(), "x-site-host"];
  const headers: Record<string, string> = {
    "x-middleware-next": "1",
    "x-middleware-override-headers": names.join(","),
    "x-middleware-request-x-site-host": new URL(request.url).host,
  };
  for (const [k, v] of request.headers) headers["x-middleware-request-" + k] = v;
  return new Response(null, { headers });
}
```

`async` middleware is supported. A thrown error (or a rejected promise) fails
closed with `503 middleware failed` and is logged with its message; in dev the
message is included in the response body.

To add headers to every response without short-circuiting, return a
pass-through response:

```typescript
export function middleware(request: Request) {
  return new Response(null, {
    headers: { "x-middleware-next": "1", "x-frame-options": "DENY" },
  });
}
```

Repeated `Set-Cookie` headers are preserved individually (use
`headers.append("set-cookie", ...)`).

## The request

`request` is a standard Web `Request`: `request.url` is the absolute URL the
client used (built from the `Host` header, so
`new URL("/login", request.url)` redirects on the right host),
`request.headers.get("cookie")` is case-insensitive, and
`request.cookies.get(name)` returns `{ name, value }` like Next.js. Behind a
reverse proxy that rewrites `Host`, set
[`server.trustProxy`](/docs/reference/config/#server) so the original
`X-Forwarded-Host` / `X-Forwarded-Proto` are used.

## Scoping with `matcher`

By default middleware runs for every page request, API route
(`/api/*`) and server action, but skips static assets (requests whose path ends
in a file extension such as `.css`, `.js`, `.png`, `.woff2`). Export a
Next-compatible `config.matcher` to choose exactly which paths run it:

```typescript
export const config = {
  matcher: [
    "/dashboard/:path*",          // /dashboard and everything below it
    "/account",
    "/((?!_next|favicon.ico).*)", // regex group with a negative lookahead
  ],
};
```

Supported syntax: literal paths, `:name`, `:name*`, `:name+`, `:name?`,
parenthesised regular expressions, and `{ source: "/path" }` objects. When a
matcher is declared it applies to every path, including assets. `has`,
`missing` and `locale` conditions are not supported by the embedded runtime and
fail the middleware with an explanatory error.

Middleware never runs for the files the build generates (content-hashed
scripts and stylesheets such as `/styles.<hash>.css`, and everything under
`/chunks/`, `/workers/`, `/_krate/` and `/__krate/` except server actions),
whatever the matcher says. That is what a Next.js matcher excluding
`_next/static` and `_next/image` means, so such a matcher works unchanged.

A server action is posted to `/__krate/action/<id>`, but middleware sees the
page the action was posted from (from the `X-Krate-Return` header the client
sends, or the `Referer` of a form posted without JavaScript), as in Next.js,
where actions post to the page URL. The matcher is tested against that path,
and the action still runs at its own endpoint (a rewrite does not move it).
If the request names no page at all (no `Referer`, for example under
`Referrer-Policy: no-referrer`) middleware sees the action path, and a redirect
it answers with is not followed: the action POST gets a 400 that says so.
The page is whatever the client says it is, so check authorization inside the
action as well, as the Next.js docs advise.

## How it's wired

- `middleware.ts` is compiled to `.krate/middleware.js` during the build.
- By default it runs in the **embedded QuickJS runtime**, from a pool of VMs
  (one request does not wait for another). Set `ssr.middlewareRuntime: "node"`
  (or `"bun"` / `"deno"`) to run it in the sidecar instead. The embedded
  runtime has the same Web APIs as [API routes](/docs/reference/api-runtime-compat/),
  and the build warns with [`KR7160`](/docs/reference/diagnostics/#kr7160) when
  middleware uses one it lacks. A middleware that imports a Node built-in or a
  database driver, or whose code (or a package it imports) uses a Node global
  such as `__dirname` or `process.cwd()` without a feature check, cannot run
  there: the build then compiles it for the Node sidecar on its own (unless
  `ssr.middlewareRuntime` is `"quickjs"` by name), and `krate migrate nextjs` writes
  `ssr.middlewareRuntime: "node"` for such a middleware. If a middleware fails
  to load, `krate start` refuses to start (the Node sidecar and the serverless
  handler answer 503) instead of serving without it.
- In `krate dev`, the module is reloaded whenever `.krate/middleware.js`
  changes (and picked up if you add it while the server runs).
- Combined with [redirects & rewrites](/docs/features/redirects-rewrites/),
  middleware gives you request-level control over routing.

## Use cases

- **Auth** - redirect unauthenticated users. `@krate/auth` does this from
  `auth.protect` rules, see [Authentication](/docs/features/authentication/).
- **Bot detection** - serve a custom response to known bots.
- **A/B testing** - rewrite requests to different variants.
- **Header injection** - set security headers per route.
