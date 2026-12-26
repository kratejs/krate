# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/runtime

Signals, the router, and the server helpers of Krate.

[![npm](https://img.shields.io/npm/v/@krate/runtime?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/runtime) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Runtime API](https://krate.js.org/docs/reference/runtime-api/) · [Reactivity](https://krate.js.org/docs/core-concepts/reactivity/) · [React compatibility](https://krate.js.org/docs/guides/react-compatibility/)

## Install

```sh
npm install @krate/runtime
```

New projects have it already. Needs Node 20 or newer.

## Example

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

React code works too: `useState` and `useEffect` from `react` compile to the same signals. A page
gets only the parts of this package that it uses.

On the server:

```tsx
import { cookies, notFound } from "@krate/runtime/server";

export default async function Post({ params }) {
  const { slug } = await params;
  const theme = (await cookies()).get("theme")?.value;
  if (!slug) notFound();
  return <article class={theme}>{slug}</article>;
}
```

## What is in it

| For | What there is |
|---|---|
| **State** | `createSignal`, `createMemo`, `createEffect`, `createReducer`, `onMount`, `onCleanup`, `untrack` |
| **State without JavaScript** | `createCSSToggle`, `createCSSChoice`, `createCSSGroup`, `createCSSFlags`, `createCSSRange`, `createCSSStack` |
| **Data** | `createResource`, `createContext`, `getFormStatus`, `requestFormReset` |
| **Router** | `navigate`, `useRouter`, `usePathname`, `useParams`, `useSearchParams`, `redirect`, `notFound` |
| **Class names** | `clsx`, `cn`, `cva`, `Slot` |
| **DOM** | `h`, `mount`, `hydrate`, `insert` |

<details>
<summary><b>Subpath exports</b></summary>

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

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
