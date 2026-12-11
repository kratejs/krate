# @krate/motion

Animations for [Krate](https://krate.js.org) with the API of
[Framer Motion](https://motion.dev/docs/react) (`motion/react`):
`motion.div` and every HTML and SVG element, variants with staggered
children, gestures, drag, layout and `layoutId` animations,
`AnimatePresence`, `useScroll`/`useTransform`/`useSpring` and `animate()`.
No React ships to the page.

```sh
pnpm add @krate/motion
```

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

The compiler turns every motion element into the plain element it stands
for: its static HTML is the initial state, its Motion props re-animate when
the signals they read change, and motion values write straight to the
element on one batched frame loop. Opacity, transform, filter and clip-path
run on the Web Animations API when the transition allows it. Drag, layout
and gesture code ships only with the elements that use it.

In a `"use client"` component (a Preact island) the build resolves
`@krate/motion` to `@krate/motion/island`, the same API rendered by Preact
over the same engine, so a `motion/react` module runs with the import
changed to `@krate/motion`.

Other exports: `m` (for `LazyMotion`), `MotionConfig`, `LayoutGroup`, `LazyMotion`,
`Reorder`, the hooks and `animate()`. `@krate/motion/island` and `@krate/motion/engine`
are the Preact and framework-free builds. `krate migrate nextjs` moves `framer-motion` and
`motion/react` imports to `@krate/motion` when every imported name is provided.

See https://krate.js.org/docs/features/motion/ for the full API and what
differs from Framer Motion.

Code ported from Framer Motion / Motion (framer-motion, motion-dom,
motion-utils) is used under the MIT License, see NOTICE.
