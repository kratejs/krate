---
title: Styling
order: 6
description: Style pages with CSS Modules, a Go-native Tailwind, and a built-in CSS pipeline.
---

# Styling

Krate ships a CSS pipeline built into the compiler: CSS Modules, Go-native
Tailwind, duplicate-declaration folding, minification, and `@import` inlining. No
PostCSS or extra tooling is required.

## Local stylesheet imports

Krate resolves each local `@import` relative to the stylesheet containing it.
The compiler preserves cascade order and rebases relative asset URLs. A cycle
produces a warning and Krate skips the circular edge.

A stylesheet can nest imports up to 256 levels and expand up to 65,536 local
files, counting repeated imports. If a build reaches either limit and needs
another import, it fails. Flatten long chains or reduce repeated imports before
rebuilding.

## CSS Modules

Files named `*.module.css` are scoped automatically:

```css
/* Card.module.css */
.card {
  padding: 1rem;
  border-radius: 8px;
}
```

```tsx
import styles from './Card.module.css';

export default function Card() {
  return <div class={styles.card}>...</div>;
}
```

- Class names are hashed: `className` -> `className_<fnv32a_hash>`.
- The hash is **FNV-32a of the absolute file path** (6-char base36), so it's
  deterministic per file and stable across builds.
- Scoping is tokenizer-based: strings, comments, `url(...)`, attribute
  selectors, and `:global(...)` are handled correctly. `:global(.x)` stays
  unscoped (the wrapper is removed); a bare `:global` or `:local` switches the
  mode for the rest of the selector.
- `@keyframes` names defined in a module are scoped, and `animation` /
  `animation-name` references are rewritten; use `@keyframes :global(name)` to
  keep a name global.
- `composes: other;`, `composes: a b;`, `composes: x from global;` and
  `composes: x from "./base.module.css";` add the composed classes to
  `styles.<name>` and are removed from the output CSS.
- Dashed names have camelCase aliases: `styles["card-title"]` and
  `styles.cardTitle` are the same class.

## Tailwind CSS

Krate's Tailwind is **Go-native** - no PostCSS, no Node at build time - and
follows the **Tailwind v4 CSS-first** model.

```typescript
tailwind: {
  enabled: true,
  scanDirs: ["src"],          // or: content: ["./src/**/*.{tsx,mdx}"]
  preflight: true,            // base reset (default; false to opt out)
  strict: false,              // warn on classes that produce no rule
  darkMode: "media",          // "media" | "class" | "selector"
}
```

A new project gets this set up, with a theme and base styles, from
`npx create-krate-app@latest my-app --tailwind`.

As in Tailwind v4, importing Tailwind turns it on: a project stylesheet with
`@import "tailwindcss"` (or a v3 `@tailwind` directive) enables it without a
`tailwind` key in the config. Set `enabled: false` to keep it off. The preflight
reset is emitted whenever Tailwind is on, even before any utility class is used.

The reset follows the parts of Tailwind your stylesheet asks for, as Tailwind
itself does. A stylesheet with `@import "tailwindcss"` or `@tailwind base;` gets
it. A Tailwind v3 stylesheet that has only `@tailwind components;` and
`@tailwind utilities;` (no `@tailwind base`), or a v4 one that imports
`tailwindcss/theme` and `tailwindcss/utilities` without `tailwindcss/preflight`,
gets no reset, so the browser's own margins, list styles and form control
metrics stay. Setting `preflight` in `krate.config.ts` yourself overrides this
in both directions: `preflight: true` always emits the reset and
`preflight: false` never does.

If a `tailwind.config.{ts,js,mjs}` file exists, or your CSS uses `@tailwind` or
`@import "tailwindcss"`, while Tailwind is off, the build warns once
([KR7140](/docs/reference/diagnostics/)) instead of quietly shipping a stylesheet
without the reset or utilities. A directive added while `krate dev` is running
takes effect after a restart.

### Class detection

With no `content` or `scanDirs`, Krate looks for class names in `src/` and in
every project source file the build compiles: the pages, layouts and the
modules they import, wherever they live (a top-level `components/` folder
reached through a `@/*` alias, for example). Files in `node_modules` are not
scanned. Arbitrary values (`h-[1.3rem]`), variants and `md:` prefixes are
found as in any other file.

- `@source "../shared-ui"` adds a directory (or a glob such as
  `"../ui/**/*.tsx"`) to the default; it does not replace it.
- `@import "tailwindcss" source(none)` turns automatic detection off, and
  `source("../app")` replaces it with that directory.
- Setting `content` or `scanDirs` scans exactly those paths.

### CSS-first directives

Krate reads the Tailwind v4 CSS-first directives from your stylesheets (files
under the scan directories and the CSS your pages import), uses them to
configure the generator, and **removes them from the shipped CSS**:

```css
@import "tailwindcss" prefix(tw) important; /* modifiers: prefix(), important, source() */

@theme {
  --color-brand-500: #ff4d4d;
  --spacing: 0.3rem;                  /* base spacing unit */
  --text-xl--line-height: 1.6;
  --font-display: "Playfair Display", serif;
  --animate-fadein: fadein 1s ease-out;
  @keyframes fadein { from { opacity: 0 } to { opacity: 1 } }
}

@source "../shared-ui";               /* extra directory or glob, added to the default */
@source not "../shared-ui/legacy";    /* excluded directory */
@source inline("underline p-{1,2}");  /* always generate these */

@utility tab-4 { tab-size: 4; }       /* static custom utility, works with variants */
@utility pad-* { padding: --spacing(--value(integer)); }  /* functional: pad-3 */
@custom-variant theme-mid (&:where([data-theme=mid] *));
@custom-variant dark (&:where(.dark, .dark *));
```

- `@theme` is parsed with real brace matching, so nested `@keyframes` and
  values containing `}` work. Supported namespaces: `--color-*` (incl.
  `name-<shade>`), `--spacing`, `--spacing-*`, `--text-*` (and
  `--text-*--line-height`), `--font-*`, `--font-weight-*`, `--tracking-*`,
  `--leading-*`, `--radius-*`, `--shadow-*`, `--opacity-*`, `--breakpoint-*`,
  `--container-*`, `--animate-*`. `--color-*: initial` (or any
  `--ns-*: initial`, or `--*: initial`) resets a namespace. `@theme inline`,
  `static` and `default` are accepted; `@theme reference` makes variables usable
  by utilities without emitting them. Variables for namespaces Krate has no
  utilities for (`--ease-*`, `--blur-*`, ...) are still emitted and reported
  as a warning.
- Theme variables are emitted in `@layer theme { :root, :host { ... } }`. Krate
  emits every user-defined `@theme` variable (v4 emits only the used ones unless
  `static`) plus any built-in theme variable you reference as `var(--color-red-500)`,
  `var(--spacing)`, etc. in your CSS or scanned files, including the
  `bg-(--color-blue-500)` class shorthand.
- `@theme` variables stay live, as in Tailwind v4. Utilities read them through
  `var()`, so overriding one re-themes every utility that uses it:

  ```css
  @theme { --color-primary: #123456; }
  .dark { --color-primary: #fedcba; }
  ```

  `@theme inline` copies the value into the utility instead, so an override has
  no effect there. `@theme reference` variables are inlined too.
- `@utility` follows Tailwind v4. A functional utility (`name-*`) takes its
  value from the rest of the class (`name-VALUE`) through `--value()` and its
  modifier (`name-VALUE/MODIFIER`) through `--modifier()`; `--spacing()` wraps
  either. Both accept, tried in order: `integer`, `number`, `percentage`, `ratio`
  (value only), `[type]` for an arbitrary value of that type (`[length]`,
  `[color]`, `[percentage]`, `[number]`, `[integer]`, `[ratio]`, `[url]`,
  `[image]`, `[position]`, `[bg-size]`, `[line-width]`, `[family-name]`,
  `[generic-name]`, `[absolute-size]`, `[relative-size]`, `[angle]`,
  `[vector]`, or `[*]` for any), `"literal"` keywords, theme namespaces such as
  `--color-*` or your own `--tab-size-*`, and `--default(x)` for a class with no
  value or modifier. A declaration whose call cannot resolve is dropped, and a
  class that resolves nothing generates nothing, so `bg-red-500/50` is not a
  match for a utility that has no `--modifier()`.

  ```css
  @theme { --tab-size-github: 8; }
  @utility tab-* { tab-size: --value(--tab-size-*, integer, [integer]); }
  @utility text-fit-* {
    font-size: --value(--text-*, [length]);
    line-height: --modifier(--leading-*, [length], [*]);   /* text-fit-lg/tight */
    &:hover { text-decoration: underline; }
    @media print { font-size: 12pt; }
    @variant dark { color: white; }
  }
  ```

  Nested rules (`&:hover`, `.parent &`, `& > *`), at-rules (`@media`,
  `@supports`, `@layer`), `@variant name { ... }` and `@apply` work inside the
  body, in static and functional utilities alike; they are written as CSS
  nesting inside the class rule. Only `@theme` variables count for
  `--value(--spacing-*)` (Tailwind v3's numeric spacing scale is not a v4 theme
  variable). Output is checked against Tailwind v4 in
  `internal/css/testdata/tailwind_utility_golden.json`.
  `@custom-variant` supports the `(selector)` form, `@media`/`@supports`, and the
  block form with a chain of single nested rules ending in `@slot;`
  (`@media (hover: hover) { &:hover { @slot; } }`). A top-level
  `@variant name (selector);` or `@variant name { ... @slot; ... }` is the
  legacy spelling and is read as `@custom-variant`, like Tailwind v4 does.
- `@config` and `@plugin` are **not supported**: they are removed and reported
  as a warning (Krate reads `tailwind.config.{ts,js,mjs}` from the project root
  itself; JS plugins are never executed). A `@variant` block that applies a
  variant to authored CSS (inside a rule, or top level without `@slot`) is
  reported and left in place.
- Warnings are printed once per build.

### Layering

The generated stylesheet uses cascade layers like Tailwind v4:

```css
@layer theme, base, components, utilities;
@layer theme { :root, :host { --color-brand-500: #ff4d4d } }
@layer base { /* preflight */ }
@layer utilities { /* .p-4, .hover\:bg-red-500, ... */ }
@keyframes ...   /* used animations, outside the layers */
```

The Tailwind sheet is linked before page CSS. Your **unlayered** CSS therefore
beats both preflight and utilities (same as v4), your own `@layer base { ... }`
rules come after preflight, and utilities beat preflight and any layered
base/components rules. To make a utility win over an unlayered component rule,
put that rule in `@layer components`.

**Migrating a reset:** a global reset such as `*, *::before, *::after { margin: 0;
padding: 0 }` written as plain unlayered CSS now beats every utility (`p-3`,
`mt-2` compute to `0`). Unlayered CSS beats Tailwind utilities, so put resets in
`@layer base { ... }`.

### `@apply`

`@apply` is supported anywhere inside a rule body (`.btn { @apply px-4 py-2; }`,
including on one line). Plain utilities are expanded in place in utility sort
order; animation utilities also emit their `@keyframes`. Variant utilities
(`@apply hover:underline md:flex;`) and descendant-selector ones (`space-x-*`)
become CSS nesting inside the rule (`@media (hover: hover) { &:hover { ... } }`),
after the rule's own declarations, so they need a browser with native CSS
nesting. Unknown utilities cannot be expressed and are reported as build
warnings. `@tailwind` directives are stripped, and `@layer` blocks are left as
authored.

- A **candidate scanner** extracts Tailwind tokens from the whole file, in the
  spirit of Tailwind's own extractor: it does not depend on string tokenization,
  so TSX, TS, MDX, Markdown and HTML (including prose with apostrophes, regex
  literals and `${}` template interpolations) all work, and arbitrary values and
  variants containing `= ' " & > +` (`data-[state=open]:p-4`, `[&>svg]:size-4`,
  `has-[>img]:`, `nth-[2n+1]:`, `content-['x']`, `bg-[url('/a.png')]`,
  `bg-(--brand)`) are kept. As in Tailwind v4, plain words in scanned prose such
  as `hidden`, `table`, `block` or `border` can generate the matching utility.
  Dynamic fragments like `bg-${x}` generate nothing.
- With `tailwind.strict: true`, candidates that look like utilities but matched
  no rule are printed as a build warning.
- The CSS generator maps classes to rules from a built-in rule set. Output is
  **deterministic** - identical inputs always produce the same stylesheet.
- Theme configuration lives in `tailwind.config.ts`. It is **statically
  parsed** by default (no Node required); set `tailwind.executeConfig: true` to
  evaluate it in-process instead. `theme.extend` merges onto the defaults;
  top-level `theme` keys replace them. Supported keys include `colors`,
  `spacing`, `screens`, `fontFamily` (strings or arrays), `fontSize` (including
  the `[size, { lineHeight }]` form), `letterSpacing`, `animation`, `keyframes`,
  `borderRadius`, `boxShadow`, `darkMode` (`'class'`, `'media'`,
  `['selector', '.x']`, `['class', '[data-mode="dark"]']`), `prefix` and
  `important`. Unsupported or statically unevaluable entries (`plugins`,
  `presets`, `safelist`, `screens` with `{ min, max }`, computed values) are
  reported as build warnings, never ignored silently.

```tsx
<div class="p-4 hover:bg-zinc-100 dark:bg-zinc-900 w-[100px] -mt-2 bg-blue-500/50">
  Responsive, dark-mode aware, arbitrary values, negatives, color opacity.
</div>
```

Supported features:

- **Variants:** state (`hover:`, `focus:`, `active:`, `disabled:`, ...),
  `group-*`/`peer-*` (incl. named: `group-hover/item:`), `data-*`/`aria-*`/
  `has-*`/`in-*` (these match the element itself: `data-[state=open]:` is
  `.x[data-state="open"]`), responsive breakpoints from `theme.screens` (`sm:`,
  `md:`, ..., plus `min-*`/`max-*` and `min-[900px]:`; the defaults are v4's
  `40rem` to `96rem`, so they follow the browser's default font size), `dark:`,
  `motion-safe:`/`motion-reduce:`, `print:`, capability queries
  (`pointer-coarse:`, `noscript:`, `forced-colors:`, ...), positional
  (`nth-*`, `first-line:`), `not-*`, child (`*:`, `**:`), `starting:`, container
  queries (`@container`, `@container/name`, `@sm:`, `@max-md:`, `@sm/name:`,
  `@[400px]:`, sizes from `--container-*`), and arbitrary variants
  (`[&:nth-child(3)]:`, `[&_p]:`, `[@media(min-width:900px)]:`).
- **Arbitrary values** for nearly every property, with type disambiguation
  (`w-[100px]`, `bg-[url(/a.png)]`, `bg-[length:8px]`, `text-[14px]` ->
  font-size vs `text-[#fff]` -> color, `grid-cols-[repeat(3,_1fr)]`), including
  typed hints (`text-[color:var(--fg)]`).
- The v4 CSS-variable shorthand (`w-(--w)`, `text-(length:--s)`,
  `bg-red-500/(--alpha)`), arbitrary properties (`[mask-type:luminance]`,
  `[--x:1px]`, with variants), and v4 arbitrary-value normalization
  (`w-[calc(100%-2rem)]` becomes `calc(100% - 2rem)`, `m-[0_auto]`, and
  `url()` keeps its underscores).
- Negatives (`-mt-4`), color opacity modifiers (`bg-blue-500/50`,
  `from-indigo-400/50`), and arbitrary spacing multiples (`p-13`, `p-13.5`),
  scaled by the configured `--spacing` unit.
- **Animation**: `animate-spin|ping|pulse|bounce`, theme animations
  (`--animate-*`), `animate-[wiggle_1s_infinite]` and `animate-(--var)`. Every
  `@keyframes` an emitted animation references is output with the stylesheet,
  as are the `@property` registrations of the `--tw-*` composition variables.
- **Transitions** compose like v4: `duration-*` and `ease-*` set `--tw-duration`
  and `--tw-ease`, which `transition`, `transition-colors`, ... read, so
  `transition-colors duration-700` is 0.7s in any order.
- **Transforms** use the individual `translate`, `rotate` and `scale`
  properties (plus `transform` for skew and 3D rotation), so they compose with
  each other and with keyframe animations such as `animate-spin rotate-45`.
- Gradients compose like v4 (`bg-linear-*`, `bg-radial`, `bg-conic`, `from-*`,
  `via-*`, `to-*` with colors and `10%` positions, interpolated in oklab; add
  `/oklch` etc. to change it). Rings, shadows and `inset-ring` share the v4
  box-shadow composition, so `ring-2 ring-offset-2 ring-offset-white` draws
  both. `space-*` and `divide-*` style the children through a zero-specificity
  `:where(& > :not(:last-child))` selector.
- **Colors** use Tailwind v4's default palette in `oklch()` (including `mauve`,
  `olive`, `mist` and `taupe`), so `bg-red-500` is
  `oklch(63.7% 0.237 25.331)`. Opacity modifiers compile to
  `color-mix(in oklab, <color> N%, transparent)`, and `@theme --color-*`
  overrides replace any shade.
- **Filters** (`blur-*`, `brightness-*`, `grayscale`, `hue-rotate-*` including
  the negative form, `invert`, `saturate-*`, `sepia`, `drop-shadow-*`, and every
  `backdrop-*` filter; `shadow-*`, `inset-shadow-*`, `text-shadow-*` and
  `drop-shadow-*` take an opacity such as `shadow-xl/20`, which like v4 sets
  the default shadow colour's alpha to 20% and is applied to a shadow colour
  utility on the same element), **animation** (`animate-*`), **blend modes**, plus
  layout, typography, interactivity, 3D-transform, border, and background
  families.
- **Masks**: `mask-none`, `mask-[...]`, `mask-linear-*`, `mask-radial-*`,
  `mask-conic-*`, edge fades (`mask-t-from-50%`, `mask-x-to-transparent`, ...),
  and `mask-position|size|repeat|origin|clip|composite|mode|type` utilities
  compose through `--tw-mask-*` variables like v4.
- **Logical properties**: `block-*`, `inline-*`, `min-/max-block-*`,
  `min-/max-inline-*`, `mbs|mbe|pbs|pbe-*`, `inset-bs|be-*`, `border-bs|be-*`,
  `scroll-mbs|mbe|pbs|pbe-*`. Also `scrollbar-thin|none|auto`,
  `scrollbar-gutter-*`, `scrollbar-thumb|track-<color>`, `contain-*`, `tab-*`,
  `transform-fill|border|...` (transform-box), the `*-safe` and `*-baseline`
  alignment utilities and `w-dvh`/`h-dvw` style viewport sizes.
- `outline-hidden` follows v4: `outline-style: none`, with a transparent
  2px outline under `@media (forced-colors: active)` (emitted as a nested
  at-rule inside the utility's rule).
- Preflight is Tailwind v4's reset (including `[hidden]` staying hidden) and
  is emitted by default. Set `tailwind.preflight: false` to opt out.
- Scale names follow v4: `rounded-xs|sm|md`, `shadow-2xs|xs|sm`, `blur-xs|sm`.
  `container` has a `max-width` per configured breakpoint.

### Variant order, stacking, prefix and important

- Stacked variants apply left to right as in Tailwind v4: `hover:before:` is
  `.x:hover::before` and `*:hover:` is `:is(.x > *):hover`. `hover:` is gated by
  `@media (hover: hover)`.
- Rules are emitted in Tailwind's cascade order: utilities without variants
  first, then variants by Tailwind's registration order (so `disabled:` beats
  `hover:`, `dark:` beats breakpoints, and `max-md:` comes before `max-sm:`),
  breakpoints by size (compared in px across `px` and `rem`), and utilities by
  Tailwind's property order (so `pl-4` beats `px-2` regardless of name).
- Class-mode dark mode uses `:where(.dark, .dark *)`; `darkMode:
  ["class", "[data-mode=dark]"]` uses that selector instead of `.dark`.
- `prefix: "tw"` makes utilities `tw:flex` / `tw:hover:flex`; unprefixed
  utilities are then unknown. CSS variables are not prefixed.
- `important: true` marks every utility `!important`; a selector string
  (`important: "#app"`) scopes every utility under it (the Tailwind v3 form).
  The per-class `!` works as a prefix (`!p-4`) or suffix (`p-4!`).

### Differences from Tailwind

Krate implements Tailwind's utility and variant syntax but is not byte-identical
to the Tailwind CLI. **JS plugins** and the `@tailwindcss/*` plugin ecosystem
remain out of scope. Unrecognized classes produce no rule (enable
`tailwind.strict` to surface them).

Run against every class Tailwind v4.3 can generate, Krate produces a rule for
all of them and the computed styles match in Chromium except for these
deliberate differences:

- Default theme values are inlined at build time, so the sheet carries no
  `:root` block of variables. A default goes live, through `var()`, once the
  project sets it in a scanned file: `.x { --color-blue-600: red }`,
  `style={{ "--spacing": "2px" }}`, `setProperty("--spacing", ...)` or
  `[--spacing:2px]`. A default set only from CSS outside `scanDirs` (such as
  `public/`) or from a computed name is not detected; declare it in `@theme`
  and it stays live.
- Opacity modifiers on colour utilities (`bg-blue-500/50`) are emitted as
  `color-mix(in oklab, ...)` without the precomputed `srgb` fallback the
  Tailwind CLI adds, so browsers without `color-mix()` (older than Tailwind
  v4's supported browsers) get no colour for those utilities.
- The `--tw-*` composition variables keep inline `var()` fallbacks next to their
  `@property` registrations and the `@layer properties` reset.

## Sass, Less and Stylus

Krate has no Sass, Less or Stylus compiler. Importing a `.scss`, `.sass`, `.less`
or `.styl` file (including `.module.scss`) is a build error (`KR7123`) rather
than a page that silently ships without its styles. Compile the file to CSS
first, for example with the `sass` CLI in a prebuild script
(`sass src/styles.scss src/styles.css`), and import the `.css` file, or port the
styles to CSS or Tailwind.

## Invalid CSS

Krate does not rewrite your CSS, but it checks each stylesheet file for
unbalanced braces, an unclosed comment or an unclosed string. A problem is
reported as a warning with the file, line and column
([KR7141](/docs/reference/diagnostics/)). Because the sheets a page imports are
joined into one file, Krate also closes the damage at the end of the file that
caused it (a stray `}` is dropped, a missing `}` is added), so a mistake in one
file cannot swallow the rules of the next. Fix the source: the rest of the file
is shipped as written.

## Global CSS & code splitting

Keep site-wide styles in a stylesheet under `src/` and import it from the root
layout, as `create-krate-app` does:

```tsx
// src/pages/_layout.tsx
import "../styles/global.css";
```

It then goes through the same pipeline as every other stylesheet (Tailwind,
minification, content-hashed file names). A file in `public/` is served as
written and skips all of that, so keep `public/` for static assets.

Plain CSS imported or referenced in pages is collected per page, in source and
import order, and **split by source**: the syntax-highlighting sheet, each
layout, theme and component stylesheet, and the page's own CSS are written as
content-hashed `styles.<hash>.css` files that every page using them shares. A
docs theme is downloaded once and cached across all docs pages, instead of
being repeated inside a different combined file per page. Sources that the same
pages always use together are one file, a small source joins a neighbour that
is used on nearly the same pages, and a page links at most five stylesheets
besides the site-global Tailwind one. The files are linked in source order and
rules are never reordered, so the cascade you wrote is the cascade that ships,
and `@layer` blocks are preserved as authored. `krate dev` writes one stylesheet
per page.

A package that declares `"sideEffects"` in its `package.json` ships the CSS of a
module only when that module is used. With `"sideEffects": false`, or a list of
the files that do have side effects such as `["*.css"]`, a stylesheet that a
component module imports is shipped only if the page imports that component (or
names it), even through a barrel that re-exports every component: importing
`Card` from `@krate/components` brings `card.css`, not the CSS of all 50
components. A barrel that also re-exports a registry importing every component
keeps that registry's stylesheets out too, unless the page uses the registry; a
local variable or parameter that happens to share a registry export's name does
not count as a use. A package without the field keeps every stylesheet its modules
import. A component that renders another component's classes should import that
stylesheet itself. See
[Contributing -> Architecture](/docs/contributing/architecture/#css-pipeline) for
the full processing steps.

## Custom properties & theming

There's nothing special needed to use CSS custom properties - they pass through
the pipeline unchanged. The docs site uses a `:root[data-theme="dark"]` scheme
toggled at runtime for light/dark theming.
