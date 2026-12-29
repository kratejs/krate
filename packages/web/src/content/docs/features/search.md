---
title: Search
order: 8
description: Search your docs with the built-in JSON index or Pagefind.
tags:
  - search
  - pagefind
  - docfind
  - wasm
categories:
  - features
---

# Search

The docs plugin writes a JSON search index by default. Press Ctrl+K
(Cmd+K on macOS) to open the search dialog in the default theme.

## Configuration

For a large site, enable Pagefind in the docs plugin.

```ts
docs({
  contentDir: "src/content/docs",
  title: "Docs",
  search: { engine: "pagefind", maxResults: 8 },
})
```

Search is enabled by default and shows up to 10 results. Set
`search.enabled` to `false` to turn it off.

## Engines

### pagefind (recommended)

Krate indexes built HTML in process using [Pagefind](https://pagefind.app).
Deploy the entire `pagefind/` directory. The browser fetches chunks as needed
and falls back to JSON if it cannot load Pagefind. The Rust build uses the
indexer's default options.

### docfind

Older configs may specify `"docfind"`. The 0.7 site search client uses JSON
for that setting. The separate [MCP tool](/docs/features/mcp/) still uses
docfind to search Krate's own documentation.

### json

The browser searches `docs/data/search-index.json` locally. This is the
default when the docs plugin receives no engine setting.

## Improving results

Use descriptive titles and headings. Pagefind indexes the docs content marked
with `data-pagefind-body` so navigation text stays out of the results.

## Search outside docs

Install `@krate/search` and, for the styled palette, `@krate/components`.
Set `search: true` at the top level of `krate.config.ts` to build Pagefind
and a JSON fallback for explicitly published static content. Mark the body
of each public page, including pages rendered from collections.

```tsx
import { Search } from "@krate/components/search";

export default function Guide() {
  return (
    <main>
      <Search label="Find a guide" />
      <article data-krate-search="public" data-pagefind-body>
        <h1>Accounts</h1>
        <h2 id="billing" data-pagefind-filter="version:stable">Billing</h2>
        <p>Download an invoice from the billing tab.</p>
      </article>
    </main>
  );
}
```

The two markers together opt a standalone page into search. Existing docs
pages opt in through the docs plugin. The indexer skips request-time pages,
error templates, redirects, noindex pages, and pages marked
`data-krate-private` or `data-krate-draft`. It skips protected docs and
rejects an explicit public marker on a route covered by `auth.protect`.
Treat the page title and filter metadata as public too. Keep sensitive data
out of static HTML. Arbitrary middleware and database permissions cannot be
inferred at build time.

Give headings stable IDs for direct links. Use `data-pagefind-ignore` on
decorative content. On a static host, deploy both indexes. For private
sources you also need a running API or a same-origin proxy to one.

## Build your own menu

```ts
import { search, createSearch } from "@krate/search";

await search.preload(); // optional, for focus or hover
const links = await search.query("invoice", {
  sources: ["public"], filters: { version: "stable" }, limit: 6,
});

const menu = createSearch({
  public: { engine: "json", synonyms: { login: ["authentication"] } },
  commands: () => [
    { id: "print", title: "Print page", run: () => window.print() },
  ],
});
```

For a signal-driven menu, call `menu.listen()` on mount and run the returned
cleanup on unmount. Call `menu.update(value)` on input. Read `menu.groups()`
for each source's results, pending state and failures. Call
`menu.retry(source)` to retry a group. Use `menu.selected()` and
`menu.setSelected(id)` for keyboard selection. Render links with their
`href` and plain text. Use `menu.run(hit.id)` for commands in the current
results. Remote sources can return only links. Title highlights are UTF-16
start and exclusive end offsets. Pass an AbortSignal as `signal` for direct
queries and discard superseded responses in custom UIs.

The styled `Search` accepts the same source options. Its shortcut is Ctrl+K
or Cmd+K. Set `shortcut="p"` for Ctrl+P or Cmd+P, or `shortcut=""` to disable
it. Type `>print` to restrict the query to local commands or
`in:projects invoice` to query only projects. The source list also controls
group order. Use `scopes={{ "/dashboard": ["projects", "routes"] }}` to
prefer groups under a path. Scopes cannot enable a disabled provider.

## Search signed-in destinations and records

Keep the route tree and providers in a server module. The example uses
your application's `auth(request)`, membership lookup and project repository.
The lookup must check the current membership on every request. Scope the
database query to the user and workspace **before** ranking or limiting rows.

```ts
// src/api/search.ts
import { createSearchHandler } from "@krate/search/server";
import { auth } from "../auth";
import { membershipFor, visibleProjects } from "../data";

const handle = createSearchHandler({
  async context(request) {
    const session = await auth(request);
    return session?.user ? membershipFor(session.user.id) : null;
  },
  policies: {
    member: (ctx) => ctx.active,
    billing: (ctx) => ctx.permissions.includes("billing.read"),
  },
  routes: [{
    href: "/dashboard/", title: "Dashboard", policy: "member",
    children: [{
      href: "/dashboard/billing/", title: "Billing",
      keywords: ["invoice"], policy: "billing",
    }],
  }],
  providers: {
    projects: {
      permission: "member", minLength: 2, limit: 5,
      search: ({ query, context, limit, signal }) =>
        visibleProjects(context.userId, context.workspaceId, query, limit, signal),
    },
  },
});

export async function POST(request: Request) {
  return handle(request);
}
```

The route tree is explicit. Reuse server navigation definitions where possible.
Each child inherits all ancestor policies. A route without any policy stays
hidden. Set `search: false` on a parent to hide its own link while retaining
the checks for its children. Always enforce access again at the destination.

```tsx
import { Search } from "@krate/components/search";
import { invalidateSearch } from "@krate/search";

<Search
  private={{ endpoint: "/api/search", sources: ["routes", "projects"] }}
  labels={{ public: "Guides", projects: "My projects", routes: "Dashboard" }}
  debounce={150}
/>
```

The Krate auth client announces successful sign-ins, session updates and
sign-outs automatically. With other auth clients, call `invalidateSearch()`
immediately after updating the session on logout,
workspace switch, expiry or permission changes. The palette clears private
results, aborts stale work and refreshes the current query. It also clears
private state on page hide and revalidates on return and focus. It keeps no
private search history. Do not cache the endpoint in a service worker.

The endpoint accepts JSON POST requests up to 4096 bytes with `source`,
`query` (up to 160 characters), optional `limit` (1 to 30 per source), and
`filters` (string values for explicitly allowed keys). Unknown fields are
rejected. It returns private, no-store responses. Default concurrency is
eight per handler instance with a three-second timeout. Pass the supplied
signal to your data layer. Apply rate limits at the server or gateway too.

## Engine options and diagnostics

Pagefind supports `public.ranking`, `public.excerptLength` and query
`sort`. A sort or ranking request fails when Pagefind is unavailable.
The JSON client prepares tokens once and ranks titles, headings, keywords
and body text. It splits identifiers and allows a single edit in longer
title or keyword terms. Configuring synonyms selects JSON. Use
`public.index` for another same-origin JSON file and `public.pagefind` for
a Pagefind directory ending in a slash. A custom index uses an array of
`{ title, path, content, section?, keywords?, filters? }` records with
site-relative paths and arrays of strings for each filter.

Use `menu.inspect()` for asset paths and loaded JSON bytes and record count.
Pass `diagnostics(event)` to observe source, elapsed milliseconds and failure
status. No query or result text is included.

## Docs theme and compatibility

`DocsSearch` from `@krate/base-docs-theme/search` uses the public client with
its own styling, recent public links and highlighted snippets. Set the docs
plugin's `search.hotkey` to `"/"` or `"off"` to change or disable its shortcut.
Pages advertise the index with a base-aware `krate-search` meta tag. The
theme no longer fetches a docs page to discover the script. Existing widgets
can still load the hashed URL in `krate-search-src` on docs pages, wait for
`krate:search-ready`, and call `window.__krateSearch.search(query, { limit })`.
