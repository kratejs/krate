# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/three

three.js scenes in JSX, with the react-three-fiber API. No React on the page.

[![npm](https://img.shields.io/npm/v/@krate/three?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/three) [![Labs: may change in minor releases](https://img.shields.io/badge/Labs-may_change_in_minor_releases-57606a)](https://krate.js.org/docs/guides/labs/) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Docs](https://krate.js.org/docs/features/three/)

## Install

```sh
npm install @krate/three three
```

## Example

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

<details>
<summary><b>The same box as react-three-fiber writes it</b></summary>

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

</details>

## What is in it

| For | What there is |
|---|---|
| **Elements** | `<Canvas>`, every three class as an element, pointer events, portals, `extend`, `createRoot` |
| **With signals** | `createFrame`, `createThree`, `createLoader`, `createGraph` |
| **As in react-three-fiber** | `useFrame`, `useThree`, `useLoader` |
| **`@krate/three/drei`** | `OrbitControls`, `Environment` with `Lightformer`, `useGLTF` |

The page's HTML has the `<canvas>`. The scene starts in the browser.

Has code from react-three-fiber (MIT, Copyright (c) 2019-2025 Poimandres), see NOTICE.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
