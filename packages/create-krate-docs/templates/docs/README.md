# __PROJECT_DISPLAY_NAME__

A documentation site made with [Krate](https://krate.js.org).

## Start

```bash
npm install
npm run dev        # http://localhost:3000, reloads as you edit
```

| Command | What it does |
| --- | --- |
| `npm run build` | Production build into `dist/` |
| `npm run serve` | Build, then serve the result |
| `npm run check` | Build, then check accessibility, SEO and page size |
| `npm run typecheck` | Generate types and run `tsc` |

## Write a page

Add a Markdown or MDX file to `src/content/docs/`, and it is a page. Folders are sections of the sidebar.
`title` and `order` place the page:

```md
---
title: Getting Started
order: 1
---

# Getting Started
```

## Where things are

| Path | What it is |
| --- | --- |
| `src/content/docs/` | The docs |
| `src/pages/` | The home page, the frame around it, and the 404 page |
| `src/styles/site.css` | Styles around the docs |
| `public/` | Files served as they are |
| `krate.config.ts` | Title, links, search, and the address of the site |
| `.env.example` | The variables the site reads. Copy it to `.env`, which git ignores |

The sidebar and the rest of the frame come from `@krate/base-docs-theme`.

## Put it online

```bash
npx krate deploy --target vercel   # or netlify, cloudflare, gh-pages, docker, node
```

Set your own address in `krate.config.ts` first. The
[deployment guide](https://krate.js.org/docs/guides/deployment/) has the next steps for each host.

## Learn more

[Docs](https://krate.js.org/docs/) · [Customizing the docs site](https://krate.js.org/docs/guides/customizing-docs/) · [Troubleshooting](https://krate.js.org/docs/guides/troubleshooting/)
