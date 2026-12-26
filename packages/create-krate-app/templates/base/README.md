# __PROJECT_DISPLAY_NAME__

A [Krate](https://krate.js.org) app.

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

## Where things are

| Path | What it is |
| --- | --- |
| `src/pages/` | One file for each page: `about.tsx` is `/about` |
| `src/pages/_layout.tsx` | The frame around every page |
| `src/pages/404.tsx` | The page for an address that does not exist |
| `src/components/` | Your components |
| `src/styles/` | CSS for the whole site |
| `public/` | Files served as they are |
| `krate.config.ts` | Settings |
| `.env.example` | The variables the app reads. Copy it to `.env`, which git ignores |

## Put it online

```bash
npx krate deploy --target vercel   # or netlify, cloudflare, gh-pages, docker, node
```

This builds the site and writes the files the host needs. The
[deployment guide](https://krate.js.org/docs/guides/deployment/) has the next steps for each.

## Learn more

[Docs](https://krate.js.org/docs/) · [Add sign-in](https://krate.js.org/docs/features/authentication/) · [Troubleshooting](https://krate.js.org/docs/guides/troubleshooting/)
