# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/scroll

Smooth scrolling with the Lenis API. No dependency on Lenis or React.

[![npm](https://img.shields.io/npm/v/@krate/scroll?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/scroll) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Docs](https://krate.js.org/docs/features/smooth-scroll/)

## Install

```sh
npm install @krate/scroll
```

## Example

Put it around the site:

```tsx
// src/pages/_layout.tsx
import { SmoothScroll } from '@krate/scroll';
import '@krate/scroll/style.css';

export default function Layout(props: { children?: any }) {
  return (
    <SmoothScroll root options={{ lerp: 0.1, anchors: true }}>
      {props.children}
    </SmoothScroll>
  );
}
```

Then read or move the scroll anywhere:

```tsx
import { createScrollState, useLenis } from '@krate/scroll';

export function Progress() {
  const state = createScrollState();
  const lenis = useLenis();
  return <button onClick={() => lenis.scrollTo('top')}>{Math.round(state.progress() * 100)}%</button>;
}
```

## What is in it

| Import | What it has |
|---|---|
| `@krate/scroll` | `SmoothScroll` (also `ReactLenis`), `useLenis`, `createLenis`, `createScrollState`, `LenisContext` and the class `Lenis` |
| `@krate/scroll/snap` | `Snap` |
| `@krate/scroll/style.css` | The stylesheet Lenis recommends |
| `@krate/scroll/engine` | `Lenis` without a framework |

The markup renders on the server, and the router scrolls through it when you follow a link. In a
`"use client"` component the same import gives the API of `lenis/react`.

Follows [Lenis](https://github.com/darkroomengineering/lenis) 1.3 (MIT, darkroom.engineering), see NOTICE.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
