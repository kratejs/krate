# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/motion

Animations with the Framer Motion API, compiled to signals. No React on the page.

[![npm](https://img.shields.io/npm/v/@krate/motion?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/motion) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Docs and what differs from Framer Motion](https://krate.js.org/docs/features/motion/)

## Install

```sh
npm install @krate/motion
```

## Example

```tsx
import { createSignal } from '@krate/runtime';
import { AnimatePresence, motion } from '@krate/motion';

export default function Panel() {
  const [open, setOpen] = createSignal(false);
  return (
    <main>
      <motion.button whileHover={{ scale: 1.05 }} whileTap={{ scale: 0.95 }} onClick={() => setOpen(!open())}>
        Toggle
      </motion.button>
      <AnimatePresence>
        {open() && (
          <motion.section initial={{ opacity: 0, y: -10 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }}>
            Hello
          </motion.section>
        )}
      </AnimatePresence>
    </main>
  );
}
```

## What is in it

| For | What there is |
|---|---|
| **Elements** | `motion.div` and every HTML and SVG element, variants, staggered children |
| **Gestures** | Hover, tap, drag |
| **Layout** | `layout`, `layoutId`, `LayoutGroup`, `AnimatePresence`, `Reorder` |
| **Hooks and functions** | `useScroll`, `useTransform`, `useSpring`, `animate()` |
| **Setup** | `MotionConfig`, `LazyMotion`, `m` |

The first state of an animation is in the HTML. Drag, layout and gesture code goes only to pages that
use it.

## Coming from Framer Motion

Change the import from `framer-motion` or `motion/react` to `@krate/motion`.
`krate migrate nextjs` does it for you when every name you import exists here.

In a `"use client"` component the same import gives the Preact build, `@krate/motion/island`.
`@krate/motion/engine` has the engine without a framework.

Has code from [Motion](https://motion.dev) under the MIT License, see NOTICE.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
