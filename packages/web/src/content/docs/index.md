---
title: Welcome to Krate
order: 1
description: "Write React and Next.js. Ship no React. Krate prerenders pages by default; any route can switch to SSR, ISR, streaming SSR or partial prerendering."
sidebar:
  label: Overview
  order: 1
template: hero
hero:
  title: Write React and Next.js. Ship no React.
  tagline: "Static-first: pages prerender to HTML by default, and any route can switch to SSR, ISR, streaming SSR or partial prerendering."
  actions:
    - link: /docs/getting-started/
      text: Get started
    - link: https://github.com/kratejs/krate
      text: GitHub
      variant: secondary
tags:
  - homepage
  - overview
categories:
  - general
---

:::warning Active development
Krate is under **active development** and is not yet stable. APIs, generated
output, and configuration may change between releases.
:::

**Krate** is a static-first web framework, not a static-only one. It compiles
TSX/JSX pages into static HTML at build time and generates a small hydration
bundle for interactive pages. A route can also use SSR, ISR or streaming.

The Rust compiler runs config files and `generateStaticParams` on Opon.
Node runs the npm wrapper and is the default for server JavaScript.
See [Upgrading](/docs/guides/upgrading/#from-06-to-07) for the 0.7 alpha.

## Highlights

- **Static by default** - every page is pre-rendered to static HTML; hydration binds signals to the DOM via `data-k`/`data-kh` markers only where needed.
- **Fine-grained signals** - `createSignal` / `createEffect` / `createMemo`, with no virtual DOM.
- **File-based routing** - `src/pages/` maps to URLs, with nested routes, dynamic segments (`[param]`), and `_layout.tsx` layouts.
- **Component tiers** - static, client, server (`@server`), and runtime (`@runtime`, rendered at request time by the renderer) components in one page.
- **Full CSS pipeline** - CSS Modules (FNV-32a scoping), built-in Tailwind, minification, and `@import` inlining.
- **SSR, ISR & streaming** - every page is a static shell; ISR revalidates cached page bodies and streaming resolves dynamic regions per request.
- **SPA router** - client-side navigation with DOM tree reconciliation; state, focus, and scroll survive transitions.
- **Plugin system** - plugins written in JavaScript or TypeScript, run by the engine inside Krate and typed with `@krate/plugin`.
- **Docs search** - use the built-in JSON index or enable [Pagefind](/docs/features/search/) for chunked search.

## A taste

```tsx
import { createSignal } from '@krate/runtime';

export default function Counter() {
  const [count, setCount] = createSignal(0);
  return (
    <div>
      <span>{count()}</span>
      <button onClick={() => setCount(c => c + 1)}>+</button>
    </div>
  );
}
```

The `<span>{count()}</span>` becomes server-rendered HTML at build time, and the
hydration bundle registers an effect that updates just that text node when
`setCount` is called.

Curious how the compiler turns that source into HTML? See
[Contributing -> Architecture](/docs/contributing/architecture/).

## Where to go next

| Goal | Page |
|------|------|
| Install and scaffold | [Getting Started](/docs/getting-started/) |
| Configuration options | [Configuration](/docs/configuration/) |
| Every CLI command | [CLI Reference](/docs/cli/) |
| Signals and effects | [Reactivity](/docs/core-concepts/reactivity/) |
| Routing and layouts | [Routing & Layouts](/docs/core-concepts/routing/) |
| Coming from React | [React Compatibility](/docs/guides/react-compatibility/) |
