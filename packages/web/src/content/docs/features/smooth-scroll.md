---
title: Smooth scrolling
description: Smooth scrolling with @krate/scroll, which has the Lenis API (lenis, lenis/react, lenis/snap) and works with the SPA router.
order: 21
---

# Smooth scrolling

`@krate/scroll` smooths wheel and touch scrolling with the API of
[Lenis](https://github.com/darkroomengineering/lenis) 1.3: the `Lenis` class
from `lenis`, `ReactLenis` and `useLenis` from `lenis/react`, and `Snap` from
`lenis/snap`. It is written for Krate (it does not depend on `lenis`), renders
its markup on the server, and works with the SPA router: soft navigations
scroll through the instance.

Like Lenis, it keeps the page on native scroll and animates the scroll
position itself, so `position: sticky`, `IntersectionObserver` and
scroll-linked animations keep working.

```sh
pnpm add @krate/scroll
```

## The page instance

Put a root instance in a layout. It starts after hydration, stays mounted
across soft navigations to the pages under the layout, and measures each new
page after it renders.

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

`<SmoothScroll>` is also exported as `ReactLenis`. Its props are lenis/react's:

| Prop | |
|------|---|
| `root` | `true`: the window instance, no markup of its own. `'asChild'` or omitted: renders a wrapper `div` and a content `div` and scrolls the wrapper. |
| `options` | The `Lenis` options below. |
| `autoRaf` | Run a `requestAnimationFrame` loop (default `true`; `options.autoRaf` wins). |
| `className` / `class` | Classes of the wrapper `div`; other attributes are passed to it. |
| `ref` | Receives `{ wrapper, content, lenis }`. |

`@krate/scroll/style.css` is Lenis's recommended stylesheet
(`lenis/dist/lenis.css`; also exported as `@krate/scroll/lenis.css`).

## Reading the instance

In a component under `<SmoothScroll>` (or anywhere on the page, for the root
instance):

```tsx
import { createScrollState, useLenis } from '@krate/scroll';

export function Progress() {
  const state = createScrollState(); // signals
  const lenis = useLenis((l) => console.log(l.scroll)); // runs on every scroll event
  return (
    <div>
      <span>{Math.round(state.progress() * 100)}%</span>
      <button onClick={() => lenis.scrollTo('#pricing', { offset: -80 })}>Pricing</button>
    </div>
  );
}
```

- `useLenis(callback?, deps?, priority?)` runs `callback` with the instance
  once it has mounted and on every scroll event after, lower `priority`
  first. A Krate component runs once, so it returns a live handle rather than
  a value: properties read the current instance and methods call it (they do
  nothing until it has mounted). `deps` is accepted and ignored; the callback
  reads signals directly.
- `createLenis()` returns the instance as a signal (`undefined` until mounted).
- `createScrollState(priority?)` returns signals for `scroll`, `progress`,
  `velocity`, `direction`, `limit`, `isScrolling` and `isStopped`.

## The Lenis class

`new Lenis(options)` (the default and the named export) works as in Lenis:

```ts
import Lenis from '@krate/scroll';

const lenis = new Lenis({ autoRaf: true });
lenis.on('scroll', ({ scroll, velocity, direction, progress }) => {});
lenis.scrollTo('#contact', { offset: -100, duration: 1.2, onComplete: () => {} });
```

Options: `wrapper`, `content`, `eventsTarget`, `smoothWheel`, `syncTouch`,
`syncTouchLerp`, `touchInertiaExponent`, `duration`, `easing`, `lerp`,
`infinite`, `orientation`, `gestureOrientation`, `touchMultiplier`,
`wheelMultiplier`, `autoResize`, `prevent`, `virtualScroll`, `overscroll`,
`autoRaf`, `anchors`, `autoToggle`, `allowNestedScroll` (`true` or
`'smooth'`), `naiveDimensions` (and the deprecated
`__experimental__naiveDimensions`), `stopInertiaOnNavigate` and
`respectReducedMotion`, with Lenis's defaults.

- `scrollTo(target, options)`: a number, a selector, `'#id'`, an element, or
  `'top'`, `'left'`, `'start'`, `'bottom'`, `'right'`, `'end'`; options
  `offset`, `lerp`, `duration`, `easing`, `immediate`, `lock`, `force`,
  `onStart`, `onComplete`, `userData` and `programmatic`. Element targets
  honor `scroll-margin` and the wrapper's `scroll-padding`.
- `raf(time)`, `start()`, `stop()`, `resize()`, `reset()`, `destroy()`,
  `on`/`off` for `scroll` and `virtual-scroll`, and `Lenis.get(element)`.
- `animatedScroll`, `targetScroll`, `actualScroll`, `scroll`, `velocity`,
  `lastVelocity`, `direction`, `progress`, `limit`, `isScrolling` (`false`,
  `'native'` or `'smooth'`), `isStopped`, `isLocked`, `isSmooth`,
  `isHorizontal`, `isTouching`, `rootElement`, `options`, `dimensions`,
  `className`, `time`, `userData` and `prefersReducedMotion`.
- The classes `lenis`, `lenis-smooth`, `lenis-scrolling`, `lenis-stopped`,
  `lenis-locked` and `lenis-autoToggle` go on `<html>` (or the wrapper).
- `data-lenis-prevent` lets an element and its children scroll natively;
  `data-lenis-prevent-wheel`, `-touch`, `-vertical` and `-horizontal` limit
  that to one input or axis.

## Snap

```ts
import Snap from '@krate/scroll/snap';

const snap = new Snap(lenis, { type: 'mandatory', duration: 0.6, onSnapComplete: ({ index }) => {} });
snap.addElements(document.querySelectorAll('section'), { align: 'start' });
const remove = snap.add(1200);
```

`type` is `'mandatory'`, `'proximity'` (with `distanceThreshold`, default
`'50%'` of the viewport) or `'lock'`; `debounce`, `lerp`, `easing`,
`duration`, `onSnapStart` and `onSnapComplete` work as in lenis/snap, with
`add`, `addElement` (`align`: `start`, `center`, `end`, `ignoreSticky`,
`ignoreTransform`), `addElements`, `next`, `previous`, `goTo`, `resize`,
`start`, `stop` and `destroy`. A page that does not import
`@krate/scroll/snap` ships none of it.

In a Krate page, create the snap once the instance is there:

```tsx
import { createEffect, onCleanup } from '@krate/runtime';
import { createLenis } from '@krate/scroll';
import Snap from '@krate/scroll/snap';

export default function Sections() {
  const lenis = createLenis();
  createEffect(() => {
    const l = lenis();
    if (!l) return;
    const snap = new Snap(l, { type: 'mandatory' });
    snap.addElements(document.querySelectorAll<HTMLElement>('.panel'));
    onCleanup(() => snap.destroy());
  });
  return <main>{/* .panel sections */}</main>;
}
```

## The SPA router

A window instance (`root`, or `new Lenis()` on the window) registers itself
with the router. On a soft navigation the router asks it to measure the new
page, then scrolls through it: to the top of a new page, back to the saved
position on back/forward, and to the target of a hash. Without an instance
the router scrolls natively. With `stopInertiaOnNavigate`, clicking an
internal link to another page stops the inertia.

Scrolls to the top and back to a saved position are instant. A hash scroll is
smooth when `anchors` is set (its object form is passed to `scrollTo`), and
instant otherwise.

## Reduced motion

`respectReducedMotion` defaults to `true`, as in Lenis: under
`prefers-reduced-motion: reduce`, input is not smoothed (`lerp` 1) and
`scrollTo` jumps. It reads the media query on every scroll, so a change in the
system setting applies at once. The router's own scrolls follow the same
rule, so hash links are instant then even with `anchors`.

## Islands

In a `"use client"` component the build resolves `@krate/scroll` to its
island build: `ReactLenis`, `useLenis` and `LenisContext` are lenis/react's
hooks rendered by Preact, so lenis/react code works unchanged there. A
`useLenis()` in an island finds a root instance mounted by a Krate layout, and
the other way round. In a real-React island it renders with React.

## With @krate/motion

Smooth scrolling animates the native scroll position, so `useScroll()` and
`scroll()` from `@krate/motion` follow it without
any wiring. To drive the instance from Motion's frame loop instead of its
own:

```ts
import { cancelFrame, frame } from '@krate/motion';

const lenis = new Lenis({ autoRaf: false });
const update = ({ timestamp }: { timestamp: number }) => lenis.raf(timestamp);
frame.update(update, true);
// later: cancelFrame(update);
```

(`<SmoothScroll options={{ autoRaf: false }}>` with the same `frame.update`
call in its `ref` does the same for the component.)

## Size

Measured on the `TestBrowserScroll` fixture (minified, gzipped): a page with a
root `<SmoothScroll>` in its layout ships about 7.5 KB of JavaScript beyond
the runtime; `@krate/scroll/snap` adds about 1.1 to 1.8 KB to the page that
imports it.

## Migrating from Next.js

`krate migrate nextjs` points `lenis`, `lenis/react`, `lenis/snap`,
`@studio-freight/lenis`, `@studio-freight/react-lenis` and
`lenis/dist/lenis.css` imports at `@krate/scroll`, and adds it to
`package.json`. lenis/react's `Lenis` and default exports are the component,
which `@krate/scroll` exports as `ReactLenis` (its `Lenis` is the class), so
those imports are renamed: `import { Lenis } from 'lenis/react'` becomes
`import { ReactLenis as Lenis } from '@krate/scroll'`.

## Differences from Lenis

- `lenis/vue` and `lenis/nuxt` are not provided; the migration reports them.
- In a Krate page `useLenis()` returns a live handle and does not re-render,
  and `LenisContext`'s `lenis` is a signal getter. Islands have lenis/react's
  behavior.
- In a Krate page, attributes passed through a spread to `<SmoothScroll>` are
  read once.
- A plain `<a href="#id">` adds a history entry the router did not create, so
  back to it scrolls to the hash rather than to a saved position (as without
  smooth scrolling).
- `window.lenisVersion` reports `1.3.29`, the Lenis API version implemented.
