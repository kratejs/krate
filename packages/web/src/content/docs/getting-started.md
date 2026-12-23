---
title: Getting Started
order: 2
description: Scaffold a Krate project with the React or signals starter, run it, and build your first interactive page.
head:
  - - meta
    - property: og:type
      content: article
tags:
  - install
  - scaffold
categories:
  - general
---

# Getting Started

Krate compiles React-style TSX to static HTML plus a small hydration runtime.
This guide scaffolds a project, runs it, and builds a first interactive page.

## Prerequisites

- **Node.js 20+** - to run `create-krate-app` and the npm CLI wrapper, and for
  `generateStaticParams` and the SSR / API-route sidecars. A static site with a
  plain config builds without running any Node code: the `krate` binary
  evaluates `krate.config.ts` itself
- **Go 1.26+** - only needed when building the compiler from source

The published CLI ships pre-built binaries for macOS, Linux and Windows, so you
do not need Go to build a site.

## Create a project

```sh
npx create-krate-app@latest my-app
cd my-app
npm run dev
```

`create-krate-app` scaffolds a complete project: `krate.config.ts`,
`tsconfig.json`, `package.json`, a landing page, a layout, and a 404 page. In a
terminal it asks which starter to use, whether to set up
[Tailwind CSS](/docs/core-concepts/styling/#tailwind-css), and which add-ons you want; pass
`--template react|krate|dashboard` and `--tailwind` or `--no-tailwind` to choose without the
prompts, and `--ci` for a GitHub Actions workflow. The starters:

- `react` (the default) writes components the way you write them in React:
  `useState` from `"react"`, `className`, and `@types/react` for the types.
  Krate compiles them without shipping React.
- `krate` writes the native API: `createSignal` and `class`.
- `dashboard` is a larger example in the React style: sign-in, a sidebar, a chart, a
  table and forms (see [the dashboard starter](/docs/cli/#the-dashboard-starter)).

All run on the same compiler, and the two styles can be mixed in one project. The dev server
runs on http://localhost:3000 with hot reload.

`--with auth,drizzle,vitest` adds sign-in, a database or a test setup (see
[add-ons](/docs/cli/#add-ons)).

## Build and run

The scaffold installs the `krate` CLI as a project dependency, so the npm
scripts run it:

```sh
npm run dev       # dev server with hot reload (krate dev)
npm run build     # production build -> dist/ (krate build)
npm run serve     # serve the production build (krate serve)
npm run check     # build, then check accessibility, SEO and size (krate check)
npm run typecheck # generate types and run tsc (krate typecheck)
```

To use `krate` directly from the shell, install it globally with
`npm install -g @krate/core`.

## Your first interactive page

Add a page. This is ordinary React:

```tsx
// src/pages/counter.tsx
import { useState } from "react";

export default function Counter() {
  const [count, setCount] = useState(0);
  return (
    <div className="counter">
      <span>{count}</span>
      <button onClick={() => setCount((c) => c + 1)}>+</button>
    </div>
  );
}
```

- At build time the compiler renders the initial value into static HTML.
- At runtime the hydration bundle wires the button to update the `<span>`.
- There is no virtual DOM and no React runtime: the compiler rewrites `useState`
  into a signal and updates only the text node that reads `count`.

See [React Compatibility](/docs/guides/react-compatibility/) for the supported
hooks and the cases that behave differently.

### The native alternative: signals

Under the hood, state is a **signal**: a getter/setter pair that subscribes
whatever reads it. You can use the API directly, which is what the
`--template krate` starter does:

```tsx
import { createSignal } from "@krate/runtime";

export default function Counter() {
  const [count, setCount] = createSignal(0);
  return (
    <div class="counter">
      <span>{count()}</span>
      <button onClick={() => setCount((c) => c + 1)}>+</button>
    </div>
  );
}
```

`count()` reads the value and `setCount` writes it. The native API also has
`createEffect`, `createMemo` and `createResource`; see
[Reactivity](/docs/core-concepts/reactivity/).

## Coming from Next.js?

Pages, layouts, `<Link>`, route handlers and server actions map closely to
their Next.js names, and your React components stay as they are.
`krate migrate nextjs` does a dry run on an existing project and lists what it
would change and what needs manual work. See
[Migrating from Next.js](/docs/guides/migrating-from-nextjs/).

## Working with AI agents

`krate mcp` exposes the compiler, the dev server and the compiled site to AI
agents over the Model Context Protocol, so an agent can inspect pages, explain
why something hydrates, and make reversible edits. The scaffold also includes an
`AGENTS.md` for coding agents. See [MCP server](/docs/features/mcp/).

## Data fetching

An `async` component is a server component, as in Next.js: it can `await` a
`fetch` or a database call and renders per request on the SSR sidecar, with no
JavaScript sent for it.

```tsx
// src/pages/posts.tsx
export default async function Posts() {
  const posts = await fetch("https://api.example.com/posts").then((r) => r.json());
  return <ul>{posts.map((p) => <li>{p.title}</li>)}</ul>;
}
```

See [Async Server Components](/docs/features/server-components/). Krate also
has component tiers that Next.js does not, chosen with a comment on the file:

```tsx
// @server - evaluated at build time, HTML baked in
export default function ServerTime() {
  return <time>{new Date().toUTCString()}</time>;
}
```

```tsx
// @runtime - evaluated per request, streamed via Suspense
export default function PriceTag({ price }) {
  return <span>{price}</span>;
}
```

Dynamic route pages receive their params as props via `generateStaticParams`.
See [Data Fetching](/docs/features/data-fetching/) for the full model.

## Layouts

A `_layout.tsx` file wraps every page in its directory (and subdirectories):

```tsx
// src/pages/_layout.tsx
export default function Layout({ children }) {
  return (
    <div>
      <nav><a href="/">Home</a></nav>
      <main>{children}</main>
    </div>
  );
}
```

## Dynamic routes

Files named `[param].tsx` become dynamic segments:

```tsx
// src/pages/video/[id].tsx -> /video/abc123
export function generateStaticParams() {
  return [{ id: "abc123" }];
}

export default function VideoPage({ params }) {
  return <h1>Video {params.id}</h1>;
}
```

Each object returned by `generateStaticParams` becomes one page, so it needs a
value for every dynamic segment of the route. Numbers are written as text, and a
catch-all route (`[...path].tsx`) takes an array (`{ path: ["a", "b"] }`) or a
`"a/b"` string. An entry that misses a param, has an empty value or a value that
is not a plain path segment (`..`, a backslash, or `/` outside a catch-all), or
that produces the same page as a different entry, fails the build with
[KR7142](/docs/reference/diagnostics/) and names the entry. An exact duplicate
is built once, and the build log counts the pages it writes.

## Built-in components

Built-in components (`Head`, `Link`, `Icon`, `Image`, `Script`, `Style`) are
recognized by the compiler by name - no import needed:

```tsx
export default function Page() {
  return (
    <>
      <Head>
        <title>My Page</title>
        <meta name="description" content="A cool page" />
      </Head>
      <Icon name="lucide:heart" />
      <Image src="/photo.jpg" width={800} alt="Photo" />
      <Link href="/about">About</Link>
    </>
  );
}
```

`<Image>` compiles to a WebP-first `<picture>`: lossy WebP variants generated at
build time with original-format fallback, responsive `srcset`/`sizes`,
lazy/eager loading, blur placeholders, and `aspect-ratio`-based CLS mitigation.
`<Link>` renders an SPA-enabled `<a>` with prefetching, `replace`, `scroll`,
hash scrolling, and `aria-current` for the active route.

## Using Go

Server and runtime components, and API routes, can also be written in **Go**.
Install the Go toolchain, run `krate go:init` once for editor intellisense, then
drop a `.server.go` / `.runtime.go` component under `src/components` or a route
under `src/api`:

```go
// src/components/badge.server.go
package components

import kr "github.com/kratejs/krate/packages/compiler/goext/krate"

type BadgeProps struct {
    Label string `json:"label"`
}

// krate:component server
func Badge(p BadgeProps) kr.Node {
    return kr.Span(kr.Class("badge"), kr.Text(p.Label))
}
```

```tsx
import { Badge } from "@/components/badge.server.go";

export default function Page() {
  return <Badge label="Go!" />;
}
```

See [Go Components](/docs/features/go-components/) and
[API Routes](/docs/features/api-routes/) for the full guide.

## Next steps

- Explore [Configuration](/docs/configuration/) for the full config surface.
- Learn [Reactivity](/docs/core-concepts/reactivity/) in depth.
- See [Routing & Layouts](/docs/core-concepts/routing/) for routing features.
