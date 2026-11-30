---
title: Animations with Motion
description: Animate with @krate/motion, the Framer Motion API (variants, gestures, drag, layout, exits) compiled for Krate signals, with no React.
order: 21
---

# Animations with Motion

`@krate/motion` has the API of [Framer Motion](https://motion.dev/docs/react)
(`motion/react`): `motion.div` and every HTML and SVG element, variants with
staggered children, `whileHover`/`whileTap`/`whileInView` gestures, drag,
layout and shared-element (`layoutId`) animations, `AnimatePresence` exit
animations, `useScroll`/`useTransform`/`useSpring` motion values and
`animate()`. Code written for `motion/react` runs with the import changed to
`@krate/motion`, and no React ships to the page.

```sh
pnpm add @krate/motion
```

```tsx
import { createSignal } from "@krate/runtime";
import { AnimatePresence, motion } from "@krate/motion";

export default function Panel() {
  const [open, setOpen] = createSignal(false);
  return (
    <main>
      <motion.button
        whileHover={{ scale: 1.05 }}
        whileTap={{ scale: 0.95 }}
        animate={{ rotate: open() ? 180 : 0 }}
        onClick={() => setOpen(!open())}
      >
        Toggle
      </motion.button>
      <AnimatePresence>
        {open() && (
          <motion.section
            initial={{ opacity: 0, y: -10 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -10 }}
            transition={{ type: "spring", bounce: 0.3 }}
          >
            Hello
          </motion.section>
        )}
      </AnimatePresence>
    </main>
  );
}
```

The same component in React style (`useState`, a `"use client"` module, as
`krate migrate nextjs` leaves it) works unchanged.

## How it works

A Krate component runs once and its props are signal-tracked, so there is
nothing to re-render. The compiler turns every `<motion.div ...>` into the
plain `<div>` it stands for:

- its attributes, events, children, conditionals and lists compile as usual;
- the Motion props (`initial`, `animate`, `whileHover`, `drag`, `layout`, ...)
  move into a props getter the element's ref reads in an effect, so
  `animate={{ x: open() ? 100 : 0 }}` re-animates when `open` changes, with
  no virtual DOM diff;
- its `style` in the static HTML is the initial state (the `initial` values,
  or the `animate` values under `initial={false}`), as `motion/react` renders
  on the server, so there is no flash before hydration.

In the browser each element gets an animation node: motion values write
styles and SVG attributes straight to the element on one shared frame loop
(read, update and render steps batched per frame) and never go through
signals. Opacity, `transform`, `filter` and `clip-path` animate on the
compositor through the Web Animations API when the transition allows it;
springs become a generated `linear()` easing there. Everything else, and the
individual transforms (`x`, `scale`, `rotate`), run on the frame loop, as in
Framer Motion.

Only the features an element's props use are loaded: gestures for
`while*`/`onHover*`/`onTap*`, drag for `drag`/`dragControls`/`onPan*`, layout
for `layout`/`layoutId`. In a production build the engine is one shared,
hashed chunk that every page with motion elements loads (and the browser
caches), trimmed to what the site's pages use, and drag, layout and gestures
are small chunks of their own that only the pages using them load. A fading
`motion.div` loads about 23 KB (gzip) of engine; drag and layout add about
10 KB.

## In "use client" components

In a `"use client"` component of a server-rendered page (a Preact island) the
build resolves `@krate/motion` to `@krate/motion/island`: the same API,
rendered by Preact over the same engine, with React's semantics (re-renders,
`useState`). The island's server render is the initial state too. In a
real-React island (a module that renders a React reconciler library) it runs
as `motion/react`, which must then be installed.

## Elements and props

`motion.<tag>` exists for every HTML and SVG element; `m.<tag>` is the same
element for use with `LazyMotion`. They take the element's attributes plus:

| Prop | |
|------|---|
| `initial`, `animate`, `exit` | a target (`{ opacity: 0, x: 100 }`, keyframe arrays with `null` wildcards), a variant label or labels; `initial={false}` starts at `animate` |
| `transition` | tween (`duration`, `ease` names, cubic-bezier arrays, functions, per-keyframe `ease` and `times`), spring (`stiffness`/`damping`/`mass`, or `duration`/`bounce`, `visualDuration`, `restDelta`/`restSpeed`), `inertia`, `repeat`/`repeatType`/`repeatDelay`, `delay`, per-value transitions, `type: false` |
| `variants`, `custom`, `inherit` | named targets (also functions of `custom`); children inherit labels and are orchestrated by `staggerChildren`, `delayChildren`, `staggerDirection` and `when` |
| `style` | CSS values, motion values, the transform shorthands (`x`, `y`, `z`, `scale*`, `rotate*`, `skew*`, `originX`/`originY`, `transformPerspective`) and CSS variables; `transformTemplate` |
| `whileHover`, `whileTap`, `whileFocus`, `whileDrag`, `whileInView` + `viewport` (`once`, `amount`, `margin`, `root`) | gesture states, in Framer Motion's priority order |
| `onHoverStart/End`, `onTap`, `onTapStart`, `onTapCancel`, `onPan*`, `onDrag*`, `onAnimationStart/Complete`, `onUpdate`, `onViewportEnter/Leave` | callbacks |
| `drag` (`true`, `"x"`, `"y"`), `dragConstraints` (an object or a ref), `dragElastic`, `dragMomentum`, `dragTransition`, `dragSnapToOrigin`, `dragDirectionLock`, `dragListener`, `dragControls`, `dragPropagation` | drag |
| `layout` (`true`, `"position"`, `"size"`), `layoutId`, `layoutDependency`, `onLayoutAnimationStart/Complete` | layout and shared-element animations, with border-radius and box-shadow corrected for the scale |

Values can be numbers with units, colors (hex, rgb, hsl, mixed in linear RGB),
complex strings (box-shadow, filter, gradients), CSS variables, SVG
attributes and `pathLength`/`pathOffset`/`pathSpacing`. Unit conversion
(`height: "auto"`, `%` to `px`) measures the element.

`motion.create(Component)` (and `motion(Component)`) gives a component the
Motion props when it is declared in the module that renders it
(`const MotionLink = motion.create(Link)`); the component must pass `ref` and
`style` to its element.

## Components

- `AnimatePresence` keeps an element that a conditional or a list removes in
  the page until its `exit` animation has finished: `mode` `"sync"`, `"wait"`
  (the entering element appears after the exit) or `"popLayout"` (the leaving
  element is taken out of the layout at once), `initial={false}`, `custom`,
  `onExitComplete` and `propagate`. Keyed list rows leave one by one while the
  others stay.
- `MotionConfig`: a default `transition`, `reducedMotion` (`"user"`,
  `"always"`, `"never"`) and `nonce`.
- `LayoutGroup` namespaces `layoutId`s (`id`).
- `LazyMotion` (`domAnimation`, `domMax`, `strict`) is accepted as is: Krate
  already ships only the features each element uses. In an island, `m` with
  `LazyMotion` leaves drag and layout out of the bundle as in Framer Motion.
- `Reorder.Group` / `Reorder.Item`: a list reordered by dragging.

## Hooks and functions

`useMotionValue`, `useTransform` (ranges with `clamp`/`ease`/`mixer`, a
function, or a computed value), `useSpring`, `useVelocity`, `useScroll`
(`container`, `target`, `offset`, `axis`), `useInView`, `useAnimate` (an
`animate` scoped to an element, selectors included), `useAnimation` /
`useAnimationControls`, `useMotionValueEvent`, `useMotionTemplate`,
`useReducedMotion`, `useTime`, `useAnimationFrame`, `useCycle`,
`useDragControls`, `usePresence`, `useIsPresent` and `useWillChange`.

`animate()` animates motion values, plain values (with `onUpdate`),
elements, selectors, objects and timelines (sequences with `at` and labels)
and returns playback controls (`then`, `stop`, `cancel`, `complete`, `pause`,
`play`, `time`, `speed`). Also exported: `stagger`, `scroll`, `inView`,
`hover`, `press`, `motionValue`, `MotionValue`, `transform`, `mix`,
`interpolate`, `wrap`, `clamp`, `progress`, `pipe`, `distance`, `distance2D`,
`delay`, `transformValue`, `frame`, `cancelFrame`, `frameData`, `time`,
`spring`, `inertia`, `keyframes`, `isMotionValue`, `isValidMotionProp`,
`isDragActive` and the easings (`easeIn`, `easeOut`, `easeInOut`, `circIn/Out/InOut`,
`backIn/Out/InOut`, `anticipate`, `cubicBezier`, `steps`, `linear`,
`mirrorEasing`, `reverseEasing`).

## Krate-style code

In a Krate component a hook runs once: `useMotionValue(0)` creates the value,
`useTransform` and `useSpring` subscribe until the component unmounts. Hooks
whose React version returns a changing value return a getter in Krate code
(`const inView = useInView(ref)`, then `inView()`; `const [x, cycleX] =
useCycle(0, 100)`, then `x()`); React-style code reads them as values.
Two bridges connect signals and motion values:

```tsx
import { createSignal } from "@krate/runtime";
import { motion, motionValueSignal, signalMotionValue, useMotionValue } from "@krate/motion";

export default function Meter() {
  const [level, setLevel] = createSignal(1);
  const width = signalMotionValue(() => level() * 40); // a motion value that follows a signal
  const x = useMotionValue(0);
  const shown = motionValueSignal(x); // a getter that follows a motion value
  return (
    <div>
      <motion.div style={{ width, x }} drag="x" />
      <p>{Math.round(shown())}px</p>
      <button onClick={() => setLevel(level() + 1)}>more</button>
    </div>
  );
}
```

`createMotionValue`, `createAnimationFrame` and `createReducedMotion` are the
Krate-style names of `useMotionValue`, `useAnimationFrame` and a
`useReducedMotion` that follows changes.

## Reduced motion

`MotionConfig reducedMotion="user"` (the default) follows the device setting:
transforms and layout jump to their targets, opacity and colors still
animate. `"always"` and `"never"` force it either way. `useReducedMotion()`
returns the setting.

## Differences from Framer Motion

- In a Krate page `usePresence` and `useIsPresent` always report present: an
  exit is run by the motion elements that leave, not by the component.
  Islands have Framer Motion's behavior.
- An `AnimatePresence`, `MotionConfig` or `LayoutGroup` written inside a
  `.map()` callback reaches the motion elements of other components, but not
  the ones written in the same callback.
- The static HTML holds the initial state the build can compute: values and
  variant labels written in the same module (also through static lists). A
  variant inherited from a component in another module, a motion value in
  `style` and `transformTemplate` are applied at hydration.
- `mode="wait"` keeps the entering element hidden (`display: none`) until the
  exit has finished, where Framer Motion does not render it yet.
- Drag, layout or gesture props that reach a motion element only through a
  spread (`<motion.div {...props} />`) do not load their feature; the
  browser console says so. Write one of those props on the element.
- Layout animations do not crossfade two elements that share a `layoutId`;
  the new one starts from the old one's box. `layoutScroll`, `layoutRoot` and
  `layout="preserve-aspect"` are accepted and have no extra effect.
- Scroll-linked animations run on the frame loop (no native
  `ScrollTimeline`), and there is no optimized appear animation handoff.
- In a Krate page, `Reorder.Group` and `Reorder.Item` pass `class`,
  `className`, `id`, `role`, `title`, `tabIndex`, `aria-label` and
  `data-testid` to their element.
- A motion value used as a child (`<motion.span>{count}</motion.span>`) is
  rendered by islands only.
- Not provided: `useDomEvent`, `useInstantLayoutTransition`,
  `useResetProjection`, `animateMini` / `useAnimateMini` (use `animate`),
  `AnimateSharedLayout` (use `LayoutGroup`), the deprecated
  `useViewportScroll` / `useElementScroll` (use `useScroll`) and the
  visual-element and projection internals. The React contexts
  (`MotionConfigContext`, `PresenceContext`, ...), `usePresenceData` and
  `useReducedMotionConfig` exist in islands only.

## Migrating

`krate migrate nextjs` points `framer-motion`, `motion/react`,
`framer-motion/dom` and `motion` imports at `@krate/motion` when every name a
project imports is provided, and adds the dependency. One unsupported API
keeps every module on `framer-motion` (they nest, so they share one library)
and is listed as a manual item.
