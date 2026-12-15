# @krate/three

> **Labs.** `@krate/three` is in [Labs](https://krate.js.org/docs/guides/labs/): outside the core stability promise, and its API may change in minor releases.

A [three.js](https://threejs.org) renderer for [Krate](https://krate.js.org).
Scenes are written in JSX: `<Canvas>`, every three class as an element,
pointer events, portals, `extend` and `createRoot`. Write scenes with Krate
signals and the `createFrame`, `createThree`, `createLoader` and `createGraph`
primitives, or with the API of
[react-three-fiber](https://github.com/pmndrs/react-three-fiber) (`useFrame`,
`useThree`, `useLoader`) as is.

```sh
pnpm add @krate/three three
```

```tsx
import { createSignal } from '@krate/runtime';
import { Canvas, createFrame } from '@krate/three';
import type { Mesh } from 'three';

function Box(props: { position: [number, number, number] }) {
  let mesh: Mesh | undefined;
  const [hovered, setHover] = createSignal(false);
  const [active, setActive] = createSignal(false);
  createFrame((_state, delta) => {
    if (mesh) mesh.rotation.x += delta;
  });
  return (
    <mesh
      ref={mesh}
      position={props.position}
      scale={active() ? 1.5 : 1}
      onClick={() => setActive(!active())}
      onPointerOver={() => setHover(true)}
      onPointerOut={() => setHover(false)}
    >
      <boxGeometry args={[1, 1, 1]} />
      <meshStandardMaterial color={hovered() ? 'hotpink' : 'orange'} />
    </mesh>
  );
}

export default function Page() {
  return (
    <Canvas>
      <ambientLight intensity={Math.PI / 2} />
      <pointLight position={[10, 10, 10]} decay={0} intensity={Math.PI} />
      <Box position={[-1.2, 0, 0]} />
      <Box position={[1.2, 0, 0]} />
    </Canvas>
  );
}
```

The same `Box` in React style, as react-three-fiber writes it:

```tsx
import { useRef, useState } from 'react';
import { useFrame } from '@krate/three';
import type { Mesh } from 'three';

function Box(props: { position: [number, number, number] }) {
  const ref = useRef<Mesh>(null);
  const [hovered, setHover] = useState(false);
  const [active, setActive] = useState(false);
  useFrame((_state, delta) => (ref.current!.rotation.x += delta));
  return (
    <mesh
      {...props}
      ref={ref}
      scale={active ? 1.5 : 1}
      onClick={() => setActive(!active)}
      onPointerOver={() => setHover(true)}
      onPointerOut={() => setHover(false)}
    >
      <boxGeometry args={[1, 1, 1]} />
      <meshStandardMaterial color={hovered ? 'hotpink' : 'orange'} />
    </mesh>
  );
}
```

`@krate/runtime` and `three` are peer dependencies. `@krate/three/drei` has drei's `OrbitControls`, `Environment` with
`Lightformer` children, and `useGLTF`. In a `"use client"` component of a
server-rendered page (a Preact island) the same imports resolve to an island
build rendered by Preact, so the page ships no React runtime for the scene.

The scene is not part of the page's HTML: `<Canvas>` renders its wrapper and
`<canvas>` element on the server, and the scene mounts in the browser.

Documentation: https://krate.js.org/docs/features/three/

Parts of this package are ported from react-three-fiber (MIT, Copyright (c)
2019-2025 Poimandres); see [NOTICE](./NOTICE).
