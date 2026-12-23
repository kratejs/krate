---
title: Typed Routes & Content
description: End-to-end TypeScript safety for links, route params, and content collections.
order: 14
---

# Typed Routes & Content

Krate knows every route and content entry at build time, so it generates
TypeScript declarations for them. `<Link href>`, dynamic route params, and
content collections become fully type-checked - with no configuration and no
runtime cost.

## Generated files

Every `krate build` (and the standalone `krate types` command) writes:

| File | Purpose |
|------|---------|
| `.krate/types/routes.d.ts` | `Route`, `StaticRoute`, `DynamicRoute`, `RouteParams`, and a `routes` manifest |
| `.krate/types/content.d.ts` | One `*Data` / `*Entry` interface per collection plus `ContentTypes` (only when collections are configured) |
| `src/krate-env.d.ts` | Bridge that augments `@krate/runtime` with the above |
| `src/krate-content.d.ts` | Ambient types for the virtual `krate/content` module |
| `.krate/gen/content.ts` | Codegen'd `krate/content` module (baked entries + `getCollection`) |

All of these are generated - add them to `.gitignore` and regenerate in CI. The
`.krate/` directory is ignored by default; add `krate-env.d.ts` and
`krate-content.d.ts` too.

## Typed links

The generated `Route` is a union of your static routes plus template-literal
types for dynamic ones:

```ts
export type StaticRoute = "/" | "/about" | "/docs/getting-started";
export type DynamicRoute = `/video/${string}`;
export type Route = StaticRoute | DynamicRoute;
```

Because `src/krate-env.d.ts` augments `@krate/runtime`, `<Link href>` and
`<a href>` get autocomplete for every route. Arbitrary URLs (external links,
hashes, query strings) are always accepted, so nothing that works today breaks.

```tsx
<Link href="/docs/getting-started">Get started</Link>
<Link href="/video/abc123">Watch</Link>
<Link href="https://example.com">External</Link>
```

## Typed route params

`RouteParams` maps each dynamic pattern to its params object:

```ts
export interface RouteParams {
  "/video/[id]": { id: string };
}
```

## Content collections

Declare collections in `krate.config.ts` under `content`. Krate validates every
entry's frontmatter against the schema and generates types for it:

```ts
// krate.config.ts
import { defineConfig, defineContent } from "@krate/core";

export default defineConfig({
  content: defineContent({
    blog: {
      dir: "src/content/blog",
      schema: {
        title: "string",
        description: "string",
        date: "date",              // authored as an ISO string
        tags: "string[]",
        draft: "boolean",
        order: { type: "number", required: true },
      },
    },
  }),
});
```

`defineContent` is an optional identity helper - a plain object works too:

```ts
export default defineConfig({
  content: {
    blog: { dir: "src/content/blog", schema: { title: "string" } },
  },
});
```

Field specs are either a shorthand type string (`"string"`, `"number"`,
`"boolean"`, `"string[]"`, `"number[]"`, `"date"`) or an object with `type` and
an optional `required` flag. Unknown fields are ignored; omitted optional fields
are fine.

- `enum: ["draft", "live"]` on a string field restricts the value and types it as
  the union `"draft" | "live"`.
- A field with a `default` is filled in for every entry, so it is not optional in
  the generated type.
- `date` accepts an ISO 8601 date or date-time (`2024-01-31`,
  `2024-01-31T09:30:00Z`); anything else is a validation error.
- Hidden files and folders (editor lock files such as `.#post.md`) are skipped.
  Two files that share a slug (`post.md` and `post.mdx`) fail the build.

A **required** field that is missing - or a value of the wrong type - fails the
build (and `krate types` exits non-zero):

```text
Content error: blog: src/content/blog/post.md: missing required field "order"
```

The generated declarations type each entry:

```ts
export interface BlogData {
  author?: string;
  date?: string;
  description?: string;
  draft?: boolean;
  order: number;      // required
  tags?: string[];
  title?: string;
}
export interface BlogEntry {
  slug: string;
  path: string;
  body: string;       // raw markdown
  html: string;       // rendered HTML
  data: BlogData;
}
```

## Reading content with `getCollection`

Import `getCollection` from the virtual `krate/content` module. It returns each
collection's entries as a typed array:

```tsx
import { getCollection } from "krate/content";

export default function BlogIndex() {
  const posts = getCollection("blog")
    .filter((p) => !p.data.draft)
    .sort((a, b) => a.data.order - b.data.order);

  return (
    <ul>
      {posts.map((post) => (
        <li><a href={`/blog/${post.slug}`}>{post.data.title}</a></li>
      ))}
    </ul>
  );
}
```

Because `getCollection` returns literal data at build time, it **folds into
static HTML** - the example above ships zero client JavaScript for the list.
Supported operations include `filter`, `sort`, `find`, `slice`, and `map`
(evaluated in the embedded engine at build time). Each entry exposes:

| Field | Description |
|-------|-------------|
| `slug` | Collection-relative path without extension (e.g. `"guides/intro"`) |
| `path` | Project-relative source path |
| `data` | Parsed frontmatter, typed from the schema |
| `body` | Raw markdown (frontmatter stripped) |
| `html` | Rendered HTML |

Render an entry's body with `dangerouslySetInnerHTML`:

```tsx
const post = getCollection("blog").find((p) => p.slug === "hello");
<div dangerouslySetInnerHTML={{ __html: post.html }} />
```

Named exports (`import { blog } from "krate/content"`) also work when a
collection name is a valid identifier.

## Entry pages with `[slug].tsx`

Collections are a data source; routes come from `src/pages`. To render one page
per entry, add a dynamic route and list the entries from
`generateStaticParams`:

```tsx
// src/pages/blog/[slug].tsx
import { getCollection } from "krate/content";

export function generateStaticParams() {
  return getCollection("blog").map((p) => ({ slug: p.slug }));
}

export default function BlogPost(props: { params?: { slug: string } }) {
  const post = getCollection("blog").find((p) => p.slug === props.params?.slug);
  if (!post) return <h1>Not found</h1>;
  return (
    <article>
      <h1>{post.data.title}</h1>
      <div dangerouslySetInnerHTML={{ __html: post.html }} />
    </article>
  );
}
```

`generateStaticParams` bakes one static page per entry (`/blog/hello-collections`,
...). The route parameter is substituted before rendering, so the `find(...)`
lookup folds to the matching entry at build time - no runtime data access, and a
page's script carries at most its own post. This holds however the page reads
the param and the collection:

- `props.params.slug`, `({ params })`, `({ params: { slug } })` and
  `const { slug } = props.params`;
- the lookup inline, through `const posts = getCollection("blog")` (in the
  component or at module level), or in a module-level function or arrow function
  that only returns the chain (`function getPost(slug) { return
  getCollection("blog").find(...) }`);
- a component written as an arrow function;
- a client component that receives the post (`<Meta post={post} />`) gets that
  one post only.

The `[slug]` fallback page (see below) is built without a slug, so it carries
only the entries that have no generated page of their own; when
`generateStaticParams` returns every entry, it carries none.

A lookup that really runs in the browser (a search box filtering
`getCollection("blog")` by a signal) ships the entries it needs. Build output then
says how much, for example `KR8810 collection blog is evaluated in the browser: 40
entries (about 212.4 KB) copied into the page script`, and only the fields
the page mentions are included. Shrink it by mentioning fewer fields, or compute
the list in `generateStaticParams`.

:::note
Both places that run user TypeScript at build time resolve `krate/content`: the
Go bundler for page/component code, and the esbuild bootstrap for
`generateStaticParams` (which also carries your project's own path aliases).
The bootstrap is emitted as ESM and run on the configured runtime.
:::

## Static output & dynamic params

A dynamic route (`[slug].tsx`) that exports `generateStaticParams` and is
prerendered (no SSR, ISR or streaming) is built as the concrete pages the
function returns. Nothing serves the `[param]` template at request time, so it
is not written to the output (`dist/compare/[item]/index.html` does not exist)
and other params 404, the same as with `dynamicParams = false`. The dev server
keeps the template.

A route that is rendered at request time (SSR, ISR, streaming), or that opts in
with `export const dynamicParams = true`, keeps a **fallback template**, so any
URL matching the pattern is answered at request time. That answer has status
200: a slug with no entry renders the page's own not-found branch
(`if (!post) return <h1>Not found</h1>`), not an HTTP 404. A route with no
`generateStaticParams` keeps its template too. To close the set explicitly,
whatever the render mode, use `dynamicParams`:

The template has a placeholder for each param, which the server fills in. That
is right for a page that only writes its params out (`<h1>{params.slug}</h1>`).
When the page depends on what a param says (it looks it up, compares or
transforms it), the build notices and serves the other params per request
instead: the route then shows as `ssr` in the build output, and `krate start`
renders it with the real params. `krate deploy` to Vercel, Netlify or Cloudflare
then makes a function for it. On a host that runs no code (`--target gh-pages`,
`--static-only`, `output: "static"`) the route keeps its template and the build
warns with the name of the page. There the browser puts the params in when the page
hydrates; a page without client code keeps the placeholders. List the params in
`generateStaticParams` to get real files for them.

`generateMetadata` follows the same rule. When it only writes the params, its tags
are in the template; when it looks one up, fetches or reads `searchParams`, the
route renders per request. A page that needs the browser to render
(`localStorage`) keeps the template and gets its params when it hydrates.

```tsx
// src/pages/blog/[slug].tsx
export function generateStaticParams() {
  return getCollection("blog").map((p) => ({ slug: p.slug }));
}
generateStaticParams.dynamicParams = false;   // only the baked slugs are valid
```

With `dynamicParams = false`:

- The build emits **only** the concrete pages from `generateStaticParams`
  (`/blog/hello-collections`, ...). The `[param]` fallback template is not written.
- Requests for other params (`/blog/nope`) **404**, with no server required - the
  output is safe to host on any static CDN.

The equivalent forms are `export const dynamicParams = false` or
`export const config = { dynamicParams: false }`.

`generateStaticParams` may be a function or a const (`export const generateStaticParams = () => [...]`).

When the page is async and it, or a layout above it, reads request data
(`cookies()`, `headers()`), the listed params cannot be prerendered. They stay
server routes that render per request with their params, and any other param
404s, as in Next.js. The listed pages work in `krate serve`, the dev server and
the Node and serverless targets. A closed route that exports no
`generateStaticParams` would have no page at all, so the build fails with
`[KR7148]`.

### Site-wide static output

Add `output: "static"` to `krate.config.ts` to make the whole site static:

```ts
export default defineConfig({
  output: "static",
});
```

This does two things:

1. **Dynamic routes are closed by default** - every `[param]` route behaves as
   `dynamicParams = false` unless it opts back in with
   `export const dynamicParams = true`.
2. **Request-time rendering is disabled** - pages that would have been SSR, ISR,
   or streaming are built as plain static pages. Async pages without dynamic
   segments and dynamic async pages with `generateStaticParams` are prerendered
   at build time (with no SSR server in the output); pages that genuinely need a
   server (`dynamic = "force-dynamic"`, `headers()`, `cookies()`, `searchParams`,
   or dynamic async routes without `generateStaticParams`) fail with `[KR7103]`.

`output: "static"` is the way to guarantee that *only* statically renderable
routes exist in the build.

## The `krate types` command

Generate declarations without running a full build - useful in CI and editors:

```sh
krate types          # writes .krate/types + src/krate-env.d.ts + src/krate-content.d.ts
krate types ./site   # explicit project directory
```

A typical CI type-check:

```sh
krate typecheck
```

:::note
`krate types` discovers routes from `src/pages` and validates content
collections, but it does not run plugins. For sites whose pages are generated by
a plugin (for example the [docs plugin](/docs/features/plugins/)), run
`krate build` to include those routes in the generated declarations.
:::

For how route and collection types are generated, see
[Contributing -> Architecture](/docs/contributing/architecture/#typed-routes--content).
