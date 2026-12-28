# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/konva

2D canvas in JSX, with the react-konva API. No React on the page.

[![npm](https://img.shields.io/npm/v/@krate/konva?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/konva) [![Labs: may change in minor releases](https://img.shields.io/badge/Labs-may_change_in_minor_releases-57606a)](https://krate.js.org/docs/guides/labs/) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Docs](https://krate.js.org/docs/features/konva/)

## Install

```sh
npm install @krate/konva konva
```

## Example

```tsx
import { createSignal } from '@krate/runtime';
import { Layer, Rect, Stage, Transformer } from '@krate/konva';
import type Konva from 'konva';

export default function Editor() {
  const [x, setX] = createSignal(20);
  const [hover, setHover] = createSignal(false);
  let rect: Konva.Rect | undefined;
  let tr: Konva.Transformer | undefined;
  return (
    <Stage width={400} height={300}>
      <Layer>
        <Rect
          ref={rect}
          x={x()}
          y={20}
          width={80}
          height={50}
          fill={hover() ? 'tomato' : 'steelblue'}
          draggable
          onMouseEnter={() => setHover(true)}
          onMouseLeave={() => setHover(false)}
          onDragEnd={(e) => setX(e.target.x())}
          onClick={() => tr?.nodes([rect!])}
        />
        <Transformer ref={tr} keepRatio={false} />
      </Layer>
    </Stage>
  );
}
```

## What is in it

`<Stage>`, `<Layer>`, every Konva shape as an element, `on*` events, refs to the Konva nodes, and
`<Transformer>`.

## Coming from react-konva

Change the import from `react-konva` to `@krate/konva`. In a `"use client"` component the same import
gives the Preact build.

<details>
<summary><b>How props are applied</b></summary>

Props follow react-konva's rules: attributes are set with `setAttrs` (a
removed prop is set to `undefined`), `on*` props are bound as Konva events
in the `.react-konva-event` namespace after the attributes and rebound only
when the handler changes, and a node moved by drag keeps its position until
a prop changes it (`useStrictMode(true)` resets it on every update).

Filters are not included unless you import them.

</details>

Has code from [react-konva](https://github.com/konvajs/react-konva) under the MIT License, see NOTICE.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
