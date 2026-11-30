# @krate/scroll

Smooth scrolling for [Krate](https://krate.js.org) with the API of
[Lenis](https://github.com/darkroomengineering/lenis) 1.3: the `Lenis` class
(`lenis`), `ReactLenis` and `useLenis` (`lenis/react`) and `Snap`
(`lenis/snap`, here `@krate/scroll/snap`). Written for Krate, with no
dependency on `lenis`: the component renders its markup on the server, the
instance starts after hydration, and the SPA router scrolls soft navigations
through it.

```sh
pnpm add @krate/scroll
```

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

```tsx
import { createScrollState, useLenis } from '@krate/scroll';

export function Progress() {
  const state = createScrollState();
  const lenis = useLenis();
  return <button onClick={() => lenis.scrollTo('top')}>{Math.round(state.progress() * 100)}%</button>;
}
```

- `@krate/scroll`: `Lenis` (default export), `SmoothScroll`/`ReactLenis`,
  `useLenis`, `createLenis`, `createScrollState`, `LenisContext`.
- `@krate/scroll/snap`: `Snap` (default export).
- `@krate/scroll/style.css`: Lenis's recommended stylesheet.
- `@krate/scroll/engine`: the framework-free engine (`Lenis`).
- In a `"use client"` component the build resolves `@krate/scroll` to
  `@krate/scroll/island`, lenis/react's API rendered by Preact. In a real-React island
  it resolves to `@krate/scroll/react`, the same API over the React already on the page.

Docs: https://krate.js.org/docs/features/smooth-scroll/

The engine follows Lenis (MIT, darkroom.engineering); see NOTICE.
