# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/3d

Physically based 3D in JSX, on Google's Filament engine.

[![npm](https://img.shields.io/npm/v/@krate/3d?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/3d) [![Labs: may change in minor releases](https://img.shields.io/badge/Labs-may_change_in_minor_releases-57606a)](https://krate.js.org/docs/guides/labs/) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Docs](https://krate.js.org/docs/features/3d/) · [Design](https://github.com/kratejs/krate/blob/main/packages/3d/DESIGN.md)

## Install

```sh
npm install @krate/3d filament
```

## Example

```tsx
import { createSignal } from '@krate/runtime';
import { Canvas } from '@krate/3d';

export default function Page() {
  const [rotY, setRotY] = createSignal(0);
  return (
    <Canvas shadows bloom>
      <mesh rotation={[0, rotY(), 0]} onClick={() => setRotY(rotY() + 0.5)}>
        <boxGeometry />
        <meshStandardMaterial color="orange" roughness={0.4} />
      </mesh>
      <directionalLight intensity={1.5} position={[5, 5, 5]} castShadow />
    </Canvas>
  );
}
```

The canvas fills its parent, so give the parent a size.

## What is in it

`<Canvas>`, meshes, geometries, materials and lights as elements, `OrbitControls`, `Environment`,
`useFrame` and `useGLTF`. The compiler merges static transforms, draws equal meshes in one batch, and
turns changing props into direct engine calls.

<details>
<summary><b>The Filament version</b></summary>

`filament` is the engine in WebAssembly. The build copies it into `dist/assets/3d/`, and it is never
bundled. Its version must be the one in `materials/VERSION`, because compiled materials work with one
version only. The build warns (KR8702) when they differ.

</details>

<details>
<summary><b>Building the materials (contributors)</b></summary>

`materials/*.filamat` are compiled from `materials/src/*.mat`. Rebuild them with
`pnpm run build:materials` (needs Filament's `matc`, found through
`KRATE_FILAMENT_MATC` or `~/.krate/tools/filament/<version>/bin/matc`).

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
