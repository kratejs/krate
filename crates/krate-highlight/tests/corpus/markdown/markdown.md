---
title: Markdown & MDX
order: 8
description: Author content in Markdown or MDX - GFM, admonitions, math, diagrams, and components.
---

# Markdown & MDX

Content pages can be authored in Markdown (`.md`) or MDX (`.mdx`) - Markdown
with embedded JSX components. Both compile to static HTML at build time.

## Frontmatter

Each content page starts with YAML frontmatter:

```md
---
title: My Page
order: 2
sidebar: guides
keywords: [setup, install]
---

# Content starts here
```

| Key | Purpose |
|-----|---------|
| `title` | Page title (used in the sidebar and `<title>`) |
| `order` | Sort order within a directory (default `999`) |
| `sidebar` | Sidebar section override, or `[...]` JSON for a fully custom sidebar |
| `keywords` | Explicit search keywords for the search index |

Frontmatter is a small YAML subset: scalars, quoted strings (with the usual
`\n`, `\t`, `\uXXXX` escapes), `[a, b]` lists, nested maps, and block scalars
(`description: |` keeps line breaks, `description: >` folds them; `|-`/`>-`
strip the trailing newline). A quoted string can continue on the next lines;
the break folds to a space. Anchors, aliases and tags are not supported. A
`+++` (TOML) block, or a `---` block that is never closed, is not read; Krate
warns with the line instead of rendering it as text.

Frontmatter that is closed but malformed fails the build with the file, line and
column, instead of shipping a wrong value: a quoted value that is never closed
(`title: "bad`), text after a closing quote (`title: "a" b`), a `[` or `{` that
is never closed, or a line that is not `key: value`. Quote a value that contains
`: ` or `#`; `title: "Hello: World"` is fine.

## Markdown features

Markdown is parsed by [goldmark](https://github.com/yuin/goldmark), a
CommonMark implementation (the full CommonMark 0.31 example suite is part of
Krate's tests), with these extensions:

- **GFM** - tables, task lists, strikethrough, and `www.`/URL/email autolinks.
  Task lists render as disabled checkboxes. Each checkbox gets an
  `aria-label` from its own task text, excluding nested tasks.
- **Heading anchors** - every heading gets an `id` for deep-linking and the
  TOC. Ids are built from the heading's visible text (Unicode letters are kept,
  so `## Ünïcödé` and CJK headings work) and repeated headings get `-1`, `-2`
  suffixes.
- **Raw HTML** - HTML in a document is passed through as CommonMark specifies
  (`<kbd>`, `<details>`, `<span>`, ...). Markdown content is trusted project
  content; `javascript:`/`data:` link and image destinations are still
  removed.
- **Code fence info** - ```` ```ts title="app.ts" {1,3-5} ```` sets the language
  plus a `title` (shown in the code block header) and highlight line ranges
  (emitted as `data-highlight-lines` for your theme). `~~~` fences work too.
- **GFM alerts** - `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`
  and `> [!CAUTION]` render like the `:::note` admonitions.
