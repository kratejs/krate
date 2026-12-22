---
title: LLMs.txt
description: Emit llms.txt and llms-full.txt for AI agents and crawlers.
order: 17
---

# LLMs.txt

`llms.txt` is a growing convention that makes a docs or content site legible to
AI agents: a curated index of the site's pages, plus an optional full-text
concatenation.

Enable the built-in plugin:

```typescript
// krate.config.ts
export default defineConfig({
  plugins: [
    {
      name: "llms",
      options: {
        baseUrl: "https://example.com",
        contentDir: "src/content/docs",
        title: "My Docs",
        description: "Everything about My Project",
        // full: true,   // also emit llms-full.txt (default true)
      },
    },
  ],
});
```

`krate build` then writes two files into `outDir`:

- **`llms.txt`** - a Markdown index: the site title and description, then a
  bullet per page grouped by section (page title, URL, and description).
- **`llms-full.txt`** - the same header followed by every page's Markdown.

`baseUrl`, `title`, and `description` fall back to `site.url`, `site.name`, and
`site.description` (or the deprecated `seo.*` aliases, and the docs plugin's
options) when omitted. Set `full: false` to skip `llms-full.txt`. Drafts and pages behind
`auth.protect` are left out. Each docs page is also available as Markdown on its
own, see [Markdown pages](/docs/guides/customizing-docs/#markdown-pages).

## Krate's own docs

krate.js.org publishes `/llms.txt` and `/llms-full.txt` for the framework docs
with this plugin. For agents that read files instead of fetching URLs, the
optional `@krate/docs` package (`npm i -D @krate/docs`, same version as
`@krate/core`) ships the same pages as Markdown under `node_modules/@krate/docs`,
with an `INDEX.md` and an `llms.txt` of its own.
