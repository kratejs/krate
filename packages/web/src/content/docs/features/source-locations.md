---
title: Dev Source Locations
description: Mark rendered elements in krate dev with the JSX file, line and column that wrote them, so visual editors can map the page back to code.
order: 22
---

# Dev Source Locations

Visual editors (such as Krate Studio's design mode) need to know which line of
JSX produced an element on the page. With source locations on, `krate dev`
writes that into the rendered HTML and into the DOM the runtime creates. It is
off by default, dev only, and costs nothing when off: production builds,
`krate serve`, `krate start` and native builds never carry it.

## Turn it on

Either set the config key:

```ts
// krate.config.ts
export default defineConfig({
  devServer: { sourceLocations: true },
});
```

or start the dev server with the environment variable:

```sh
KRATE_DEV_SOURCE_LOCATIONS=1 krate dev
```

## The attributes

| Attribute | On | Value |
|-----------|----|-------|
| `data-krate-src` | Every intrinsic element written in the project's own source | `<path>:<line>:<col>` |
| `data-krate-comp` | The root elements a component instance renders | `Name@<path>:<line>:<col>` per call site, outermost first, joined with `;` |
| `data-krate-dyn` | The root elements of a `.map()` callback or of a conditional branch | `map`, `cond`, or both space separated, outermost first (`map cond`) |

`<path>` is the file relative to the project root with forward slashes.
`<line>` is 1-based and `<col>` is 1-based in UTF-16 code units, the position
of the opening tag's `<`. That is the same position the compiler's AST and the
MCP `jsx_inspect` tool use, so a location read from the page can be passed to
the tool as is.

A page renders `<Card title="Hi" />` on line 12, column 5, and `Card` returns
an `<article>` from line 2, column 10 of its file:

```html
<article class="card"
  data-krate-src="src/components/Card.tsx:2:10"
  data-krate-comp="Card@src/pages/index.tsx:12:5">
  <h2 data-krate-src="src/components/Card.tsx:2:32">Hi</h2>
</article>
```

When `Outer` renders `<Inner />` and `Inner` returns a `<p>`, the paragraph
carries both call sites:

```html
<p data-krate-src="src/components/Inner.tsx:2:10"
   data-krate-comp="Outer@src/pages/index.tsx:12:7;Inner@src/components/Outer.tsx:3:10">
```

A component that returns a fragment marks each root element. List rows and
conditional branches tell an editor that reordering them in the page is not a
move among siblings in the source:

```html
<li data-krate-src="src/pages/index.tsx:8:29" data-krate-dyn="map">a</li>
<li data-krate-src="src/pages/index.tsx:8:29" data-krate-dyn="map">b</li>
<p data-krate-src="src/pages/index.tsx:9:15" data-krate-dyn="cond">yes</p>
```

`data-krate-dyn` marks the roots of the construct only: the children of a list
row are ordinary elements of that row. Ternaries and `&&`, `||` and `??`
branches count as conditionals; a component that returns early from an `if` is
not marked.

## What is covered

- Server-rendered markup of static, server and client components, layouts and
  pages, including soft navigation (it fetches the same markup).
- DOM the runtime creates: hoisted conditional templates, list rows
  re-rendered on the client, and components created inside client lists
  (these get `data-krate-comp` from a small dev-only wrapper).
- The built-in `<Link>`: its `<a>` carries the location of the `<Link>` tag.
- External islands: an npm package component gets `data-krate-comp` on the
  root elements of its server markup, its own elements get no location. A
  project module compiled into an island bundle carries `data-krate-src` on
  its elements.
- Markdown pages (`.md`, `.mdx` under the pages directory): headings,
  paragraphs, lists, list items and tables carry
  `data-krate-src="<path>:<line>:1"` with the line of the block in the file
  (frontmatter counted). An MDX file whose JSX spans several lines gets no
  markdown locations.

Not covered: document and head elements (`html`, `head`, `body`, `title`,
`meta`, `link`, `script`, `style`, `template`, `slot`), files under
`node_modules` or in hidden directories such as `.krate`, framework and plugin
generated code, and pages rendered per request by the Node SSR sidecar
(`ssr: true`, runtime-tier components, async server components), whose server
markup has no locations; their client-created DOM does.

Hydration is unaffected: the attributes are static, the same on the server and
in the client code, and the runtime never compares them.

## Editing at a location

The MCP server reads and edits the element at a location with `jsx_inspect`,
`jsx_edit` and `list_components` (see [MCP Server](/docs/features/mcp/#visual-editing-tools)).
They are left out of the default tool profile; call them by name or start
`krate mcp --tools all`.
