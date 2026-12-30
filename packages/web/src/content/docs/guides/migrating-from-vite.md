---
title: Moving a Vite React app
order: 13
description: Move a Vite app with React Router to Krate.
---

# Moving a Vite React app to Krate

Your components stay React code: `useState`, `useEffect`, context, `className` and
JSX compile as written, and no React runtime is sent to the browser. What
changes is what Vite and React Router did around them: the entry file, the
routes and the plugins.

The biggest difference is that Krate renders every page to HTML when it builds.
Visitors see the page before any script has run, but your components also run
where there is no `window`. See [Browser-only code](#4-browser-only-code).

| Vite | Krate |
|------|-------|
| `index.html` | `metadata` in `src/pages/_layout.tsx` |
| `src/main.tsx` | none; providers go into `src/pages/_layout.tsx` |
| `<Routes>` and `<Route>` | files in `src/pages` |
| `react-router-dom` | `<Link>` and hooks from `@krate/runtime` |
| `VITE_*` variables | the same, after one line of config |
| `public/` | the same |
| `@tailwindcss/vite`, CSS modules, PostCSS setup | built in |
| `vite.config.ts` | `krate.config.ts` |

## Vue projects

If your Vite app uses Vue, keep the existing build working while you port
components. The React package changes below apply only to React projects.

Run `krate migrate . --offline` at the app root. The CLI recognises `vue` and
`vite` in dependencies or devDependencies. A Next.js configuration or Next.js
dependency takes precedence. The inventory counts `.vue`, `.sass` and `.scss`
files under `src/`, ignoring links and generated directories called
`node_modules`, `dist`, `.git` or `.krate`. It reports a root Vite config
by filename without executing it. Check inline style blocks, custom source
directories and plugin settings separately.

Use `--json` for a machine-readable inventory. A successful inventory has
`mode: "inventory"` and `canApply: false`. It writes nothing. Automatic
conversion, `--apply`, `--report` and verification are unavailable for Vue.

Start with one route in a separate Krate app. Replace Vue templates with
TSX, test event handlers after hydration and check navigation away and back.
Keep browser storage and DOM setup in client lifecycle hooks.

## 1. Swap the packages

```sh
npm uninstall vite @vitejs/plugin-react @tailwindcss/vite react-router-dom
npm install @krate/core @krate/runtime
```

Keep `react`'s types (`@types/react`) if you write TypeScript. Change the scripts
in `package.json`:

```json
{
  "scripts": {
    "dev": "krate dev",
    "build": "krate build",
    "preview": "krate serve",
    "typecheck": "krate typecheck"
  }
}
```

Replace `vite.config.ts` with `krate.config.ts`:

```ts
import { defineConfig } from "@krate/core";

export default defineConfig({
  envPrefix: ["KRATE_PUBLIC_", "VITE_"],
});
```

Vite apps split their TypeScript settings over several files. Krate reads
`tsconfig.json`, so put the settings of `tsconfig.app.json` there, and move
`resolve.alias` from the Vite config into `paths`:

```json
{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "jsx": "react-jsx",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "resolveJsonModule": true,
    "paths": { "@/*": ["./src/*"] }
  },
  "include": ["src", ".krate/types"]
}
```

For the types of `<Link>` and other Krate tags beside `@types/react`, see
[TypeScript setup](/docs/guides/typescript-setup/).

## 2. Replace index.html and main.tsx

The layout file wraps every page. Move the `<head>` of `index.html` into its
`metadata`, and the providers and the global stylesheet of `main.tsx` into the
component:

```tsx
// src/pages/_layout.tsx
import type { ReactNode } from "react";
import "../index.css";
import { CartProvider } from "../lib/cart";
import Layout from "../components/Layout";

export const metadata = {
  title: "Shop",
  description: "A small shop",
  icons: "/favicon.svg",
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <CartProvider>
      <Layout>{children}</Layout>
    </CartProvider>
  );
}
```

Then delete `index.html` and `main.tsx`. `<StrictMode>`, `createRoot` and
`<BrowserRouter>` have no replacement; you do not need them.

## 3. Turn routes into files

Move each screen to the file that matches its path:

| Route | File |
|-------|------|
| `/` | `src/pages/index.tsx` |
| `/settings` | `src/pages/settings.tsx` |
| `/products/:id` | `src/pages/products/[id].tsx` |
| `/docs/*` | `src/pages/docs/[...slug].tsx` |
| `*` | `src/pages/404.tsx` |
| a layout route (`<Route element={<Layout />}>`) | `_layout.tsx` in the folder it wraps |

Each file exports its component as the default. `lazy()` around a route is not
needed: every page loads only its own code.

A page with a parameter lists the values to build:

```tsx
// src/pages/products/[id].tsx
import { useParams } from "@krate/runtime";
import products from "../../data/products.json";

export const generateStaticParams = () => products.map((p) => ({ id: p.id }));

export default function Product() {
  const { id } = useParams();
  const product = products.find((p) => p.id === id);
  return <h1>{product?.name}</h1>;
}
```

If the values are not known at build time, render the page per request instead;
see [Data Fetching](/docs/features/data-fetching/).

### React Router

| React Router | Krate |
|--------------|-------|
| `<Link to="/a">` | `<Link href="/a/">`, no import needed |
| `<NavLink className={({ isActive }) => ...}>` | `<Link>` and `usePathname()` |
| `<Outlet />` | `{children}` of the layout |
| `useNavigate()` | `useRouter()`: `push`, `replace`, `back` |
| `useParams()`, `useSearchParams()` | the same names; `useSearchParams()` returns only the values |
| `useLocation().pathname` | `usePathname()` |
| loaders and actions | [server components](/docs/features/server-components/) and [server actions](/docs/guides/server-actions/) |

An active link:

```tsx
import { usePathname } from "@krate/runtime";

const path = usePathname();

<Link href="/settings/" className={path.startsWith("/settings") ? "active" : ""}>
  Settings
</Link>
```

### Search state in the URL

`useSearchParams()` only reads the query. Write it with the router; the page keeps
its state and the box its focus:

```tsx
import { useRouter, useSearchParams } from "@krate/runtime";

const router = useRouter();
const q = useSearchParams().get("q") ?? "";

function search(text: string) {
  router.replace(text ? `?q=${encodeURIComponent(text)}` : "/products/", { scroll: false });
}
```

[Recipes](/docs/guides/recipes/#search-with-its-state-in-the-url) has the whole page.

## 4. Browser-only code

A component runs once at build time, where `window`, `document` and `localStorage`
do not exist. If it reads them while it renders, the page still works in the
browser, but its HTML is empty until the script has run. Search engines and
visitors on a slow connection notice.

Start from a plain value and read the browser in an effect:

```tsx
// before
const [items, setItems] = useState(() => JSON.parse(localStorage.getItem("cart") ?? "[]"));
useEffect(() => localStorage.setItem("cart", JSON.stringify(items)), [items]);

// after
const [saved, setSaved] = useState<string[] | null>(null);
const items = saved ?? [];
useEffect(() => setSaved(JSON.parse(localStorage.getItem("cart") ?? "[]")), []);
useEffect(() => {
  if (saved) localStorage.setItem("cart", JSON.stringify(saved));
}, [saved]);
```

Do the same for `window.innerWidth`, `matchMedia` and `navigator`. Event handlers
and effects only run in the browser and can stay as they are.

To find pages that still have the problem, look for an empty root after a build:

```sh
krate build
grep -rl '<div id="root"></div>' dist --include='*.html'
```

## 5. Environment variables

With `envPrefix` from step 1, `.env` files and `import.meta.env.VITE_API_URL` work
as before, and so do `import.meta.env.MODE`, `DEV` and `PROD`. Variables without a
listed prefix stay on the server. See
[Environment Variables](/docs/features/environment-variables/).

- `%VITE_TITLE%` in `index.html`: use `import.meta.env.VITE_TITLE` in `metadata`.
- `define` in the Vite config: use a variable with a public prefix.

## 6. Assets and styles

These work without a change:

- files in `public/`
- `import logo from "./logo.svg"`, which gives the file's URL
- `import data from "./data.json"`
- `import "./index.css"` and `import styles from "./Card.module.css"`
- Tailwind: keep `@import "tailwindcss"` and your `@theme` in the stylesheet. Krate
  generates the classes itself.

## 7. Plugins and Vite features without an equivalent

Vite plugins do not run in Krate. What to do instead:

| Vite | Krate |
|------|-------|
| `vite-plugin-svgr` (`logo.svg?react`) | `<img src={logo} alt="" />`, `<Icon name="lucide:heart" />`, or a component with the SVG markup in it |
| `import.meta.glob` | import the files by name, or make them a [content collection](/docs/features/typed-routes/) |
| `server.proxy` | `devServer: { proxy: { "/api": "http://localhost:4000" } }` |
| `vite-plugin-pwa`, `vite-plugin-pages`, legacy builds | none; pages and code splitting are built in |

## 8. Tests

Vitest does not need Vite's React plugin to test plain functions. Give it its own
config, with your alias:

```ts
// vitest.config.ts
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  test: { environment: "happy-dom" },
});
```

Test components in a real browser against the built site; see
[Testing](/docs/guides/testing/).

## Check the result

1. `krate build` ends without errors.
2. The search for an empty root in [step 4](#4-browser-only-code) finds nothing.
3. `krate serve`, then open each route directly and through a link.
4. Reload a page that keeps state in the URL or in `localStorage`.

## See also

- [React Compatibility](/docs/guides/react-compatibility/) - what of React works, and libraries that need the real React
- [Migrating from Next.js](/docs/guides/migrating-from-nextjs/)
- [Deployment](/docs/guides/deployment/)
