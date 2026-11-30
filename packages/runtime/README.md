# @krate/runtime

The client runtime for [Krate](https://krate.js.org): signals, DOM binding and
hydration, the SPA router, resources and context. It also carries the
server-side pieces that run in Krate's SSR and API sidecars (request helpers,
cache invalidation, the request handler).

Most apps use it indirectly: the compiler turns TSX into static HTML plus a
small hydration bundle that calls into this package, and production builds ship
only the runtime features a site references. You import it directly when you
write reactive state, use router hooks, or call server-side helpers.

## Install

```sh
npm install @krate/runtime
```

New projects get it from `npx create-krate-app@latest`. Node 20 or newer.

## Usage

```tsx
import { createSignal, createEffect, createMemo } from "@krate/runtime";

export default function Counter() {
  const [count, setCount] = createSignal(0);
  const doubled = createMemo(() => count() * 2);
  createEffect(() => console.log("count is", count()));

  return (
    <button onClick={() => setCount((n) => n + 1)}>
      {count()} x 2 = {doubled()}
    </button>
  );
}
```

Server-side helpers live in subpath exports:

```tsx
import { cookies, notFound } from "@krate/runtime/server";

export default async function Post({ params }) {
  const { slug } = await params;
  const theme = (await cookies()).get("theme")?.value;
  if (!slug) notFound();
  return <article class={theme}>{slug}</article>;
}
```

## What it exports

The root export (`@krate/runtime`) covers:

- Reactivity: `createSignal` (with an optional `persist` option),
  `createEffect`, `createMemo`, `createReducer`, `createRoot`, `onMount`,
  `onCleanup`, `untrack`, and the zero-JS CSS state primitives
  (`createCSSChoice`, `createCSSToggle`, `createCSSFlags`, `createCSSGroup`,
  `createCSSRange`, `createCSSStack`).
- DOM: `h`, `mount`, `hydrate`, `insert`, plus the JSX runtime.
- Router and navigation: `navigate`, `usePathname`, `useSearchParams`,
  `useParams`, `useRouter`, `redirect`, `notFound`.
- Data and state: `createResource`, `createContext`, and the form/action
  helpers `getFormStatus`, `requestFormReset`.
- Class helpers: `clsx`, `cn`, `cva`, `Slot`.

Subpath exports (see `exports` in `package.json`):

| Subpath | Purpose |
|---|---|
| `@krate/runtime/server` | `cookies`, `headers`, `redirect`, `notFound`, `after`, `revalidatePath`, `revalidateTag`, `unstable_cache` for server components, API routes and actions |
| `@krate/runtime/cache` | On-demand revalidation and the data cache (also re-exported from `/server`) |
| `@krate/runtime/testing` | `callRoute` and `runAction` for testing API routes and server actions in-process (Node only) |
| `@krate/runtime/jsx-runtime`, `/jsx-dev-runtime`, `/jsx-types` | JSX runtime and types |
| `@krate/runtime/react-compat`, `/react`, `/react-types`, `/react-server`, `/navigation-react` | React compatibility layers |
| `@krate/runtime/highlight`, `/hints`, `/og`, `/slot` | Syntax highlighting, resource hints, Open Graph images, slots |
| `@krate/runtime/server-handler`, `/node-server`, `/cloudflare-workers`, `/assets-static`, `/cache-adapter`, `/cache-redis` | Request handler and deploy-target adapters used by `krate start` and deploy builds |

The server-handler and adapter subpaths are compiler-facing; app code rarely
imports them.

## Docs

- [Runtime API](https://krate.js.org/docs/reference/runtime-api/) - every root export
- [Reactivity](https://krate.js.org/docs/core-concepts/reactivity/)
- [Async server components](https://krate.js.org/docs/features/server-components/)
- [Caching and revalidation](https://krate.js.org/docs/guides/caching-and-revalidation/)
- [Testing](https://krate.js.org/docs/guides/testing/)
- [React compatibility](https://krate.js.org/docs/guides/react-compatibility/)

## License

Apache-2.0
