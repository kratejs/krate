---
title: 3D with three.js
description: Build three.js scenes in JSX with @krate/three, using Krate signals (createFrame, createThree) or the react-three-fiber API (useFrame, useThree).
sidebar:
  label: 3D with three.js (Labs)
order: 19
---

# 3D with three.js

> **Labs.** `@krate/three` is in [Labs](/docs/guides/labs/): outside the core stability promise, and its API may change in minor releases.

`@krate/three` renders [three.js](https://threejs.org) scenes from JSX: a
`<Canvas>`, every three class as a JSX element, pointer events with
raycasting, portals, `extend`, and `createRoot` for rendering without a
component. It comes in two styles that mix freely:

- **Krate style:** state is `createSignal`, and the scene primitives
  `createFrame`, `createThree`, `createLoader` and `createGraph` return
  accessors, like the rest of Krate.
- **React style:** it has the API of [react-three-fiber](https://r3f.docs.pmnd.rs)
  (R3F): `useFrame`, `useThree`, `useLoader`, `useGraph`, with `useState` and
  `useRef` from `react`. Code written for R3F runs with the import changed from
  `@react-three/fiber` to `@krate/three`.

```sh
pnpm add @krate/three three
```

```tsx
import { createSignal } from "@krate/runtime";
import { Canvas, createFrame } from "@krate/three";
import type { Mesh } from "three";

function Box(props: { position: [number, number, number] }) {
  let mesh: Mesh | undefined;
  const [hovered, setHovered] = createSignal(false);
  const [clicked, setClicked] = createSignal(false);
  createFrame((state, delta) => {
    if (mesh) mesh.rotation.x += delta;
  });
  return (
    <mesh
      ref={mesh}
      position={props.position}
      scale={clicked() ? 1.5 : 1}
      onClick={() => setClicked(!clicked())}
      onPointerOver={(event) => (event.stopPropagation(), setHovered(true))}
      onPointerOut={() => setHovered(false)}
    >
      <boxGeometry args={[1, 1, 1]} />
      <meshStandardMaterial color={hovered() ? "hotpink" : "orange"} />
    </mesh>
  );
}

export default function Page() {
  return (
    <main style={{ height: "100vh" }}>
      <Canvas>
        <ambientLight intensity={Math.PI / 2} />
        <spotLight position={[10, 10, 10]} angle={0.15} penumbra={1} decay={0} intensity={Math.PI} />
        <Box position={[-1.2, 0, 0]} />
        <Box position={[1.2, 0, 0]} />
      </Canvas>
    </main>
  );
}
```

The same component in React style, exactly as R3F writes it:

```tsx
import { useRef, useState } from "react";
import { useFrame } from "@krate/three";
import type { Mesh } from "three";

function Box(props: { position: [number, number, number] }) {
  const ref = useRef<Mesh>(null);
  const [hovered, hover] = useState(false);
  const [clicked, click] = useState(false);
  useFrame((state, delta) => (ref.current!.rotation.x += delta));
  return (
    <mesh
      {...props}
      ref={ref}
      scale={clicked ? 1.5 : 1}
      onClick={() => click(!clicked)}
      onPointerOver={(event) => (event.stopPropagation(), hover(true))}
      onPointerOut={() => hover(false)}
    >
      <boxGeometry args={[1, 1, 1]} />
      <meshStandardMaterial color={hovered ? "hotpink" : "orange"} />
    </mesh>
  );
}
```

## How it works

`Canvas` is a *renderer component*: it is declared with the
[`@renderer`](/docs/core-concepts/component-tiers/#renderer-components)
decorator. The compiler does not render a renderer component's children to
HTML. It compiles them into a function that `Canvas` calls in the browser,
where `@krate/three` turns the elements into three objects:

- The page's HTML contains the canvas wrapper (`<div><div><canvas>`), so the
  layout is stable before JavaScript runs. Put a no-WebGL message in
  `fallback`; it renders inside the `<canvas>` element.
- The scene mounts once the canvas has a size. It is rendered again only where
  state it reads changes: a prop such as `scale={clicked ? 1.5 : 1}` updates
  that property of that object, `{show && <mesh />}` adds or removes the mesh,
  and a `.map()` keeps, adds, removes and reorders objects by `key`.
- Components inside the canvas run once, like every Krate component. Signals,
  the scene state (`createThree`) and frame callbacks keep them current. React
  components (`useState`, `useRef`, `useEffect`, ...) work as they do elsewhere in
  Krate (see [React compatibility](/docs/guides/react-compatibility/)).
- Signals cross the canvas: a signal created on the page and read in the scene
  (`position-x={x()}`) updates that property when it changes, like a DOM binding.
- The engine is bundled with the page like an npm dependency and shares one
  copy of `three` with your code, so `instanceof THREE.Mesh` and objects you
  create yourself (`new THREE.Vector3()`) work across both.

## Canvas

```tsx
<Canvas
  camera={{ position: [0, 0, 5], fov: 50 }}
  shadows
  dpr={[1, 2]}
  frameloop="demand"
  onCreated={(state) => state.gl.setClearColor("#101014")}
  onPointerMissed={() => setSelected(null)}
>
  ...
</Canvas>
```

| Prop | Description | Default |
|------|-------------|---------|
| `gl` | Props for the default `WebGLRenderer`, a renderer instance, or a (possibly async) factory `(defaults) => renderer` | `{}` |
| `camera` | A camera instance, or props for the default camera | `{ fov: 75, near: 0.1, far: 1000, position: [0, 0, 5] }` |
| `scene` | A `THREE.Scene` instance, or props for the default scene | `{}` |
| `shadows` | `true` (PCF soft), `'basic'`, `'percentage'`, `'soft'`, `'variance'`, or `gl.shadowMap` options | `false` |
| `raycaster` | Props for the default raycaster | `{}` |
| `frameloop` | `'always'`, `'demand'` (render when something changed or on `invalidate()`), or `'never'` (render with `advance()`) | `'always'` |
| `resize` | Measuring options: `{ scroll, debounce, offsetSize, polyfill }` | `{ scroll: true, debounce: { scroll: 50, resize: 0 } }` |
| `orthographic` | Create an `OrthographicCamera` | `false` |
| `dpr` | Pixel ratio, or a `[min, max]` range clamped to the device ratio | `[1, 2]` |
| `legacy` | Disable three's color management | `false` |
| `linear` | Linear output color space instead of sRGB | `false` |
| `flat` | `NoToneMapping` instead of `ACESFilmicToneMapping` | `false` |
| `events` | The event manager factory | `events` (DOM pointer events) |
| `eventSource` | The element (or ref) pointer events are read from | the wrapper div |
| `eventPrefix` | Which event coordinates map to the pointer: `'offset'`, `'client'`, `'page'`, `'layer'`, `'screen'` | `'offset'` |
| `performance` | Adaptive performance: `{ current, min, max, debounce }` | `{ current: 1, min: 0.5, max: 1, debounce: 200 }` |
| `onCreated` | Called with the root state once the scene is set up | |
| `onPointerMissed` | Called for clicks that hit nothing | |
| `compile` | `false` keeps the whole scene on the runtime path (see [Compile-time optimizations](#compile-time-optimizations)) | `true` |
| `fallback` | Content of the `<canvas>` element, shown when WebGL is unavailable | |
| `ref` | Receives the `<canvas>` element | |
| `id`, `class`, `style`, ... | Attributes of the wrapper div | |

Props that read state (`frameloop={paused ? "never" : "always"}`) reconfigure the
root when they change; only the changed inputs are applied.

## Objects, properties and args

Every three class is an element named in camelCase: `THREE.Mesh` is `<mesh>`,
`THREE.BoxGeometry` is `<boxGeometry>`. The few names that clash with HTML or
SVG take a `three` prefix: `<threeLine>`, `<threePath>`, `<threeAudio>`,
`<threeSource>`.

- **`args`** are the constructor arguments: `<boxGeometry args={[2, 2, 2]} />`
  is `new THREE.BoxGeometry(2, 2, 2)`. When `args` change, the object is
  recreated (children, handlers and refs move to the new object).
- **Properties** are set on the object. Math types are set, not replaced:
  `position={[1, 2, 3]}` calls `position.set(1, 2, 3)`, `scale={2}` calls
  `setScalar(2)`, `color="hotpink"` calls `color.set("hotpink")`, and passing an
  instance of the same class (`position={new THREE.Vector3()}`) copies it.
- **Pierced props** reach nested properties with dashes:
  `position-x={1}`, `material-color="red"`, `shadow-mapSize={[1024, 1024]}`.
- **`attach`** says where a child goes on its parent. Geometries attach to
  `geometry` and materials to `material` by default. `attach="material-0"`
  fills an array, `attach="fog"` sets a property, and a function
  `attach={(parent, self) => { ...; return () => { ...detach } }}` does anything.
- **`<primitive object={obj} />`** places an existing object in the scene. It
  is never disposed by the renderer.
- **`dispose={null}`** keeps an object (and its children) alive when it is
  removed. Otherwise removed objects are disposed when the browser is idle.
- **`ref`** receives the three object: `let mesh: THREE.Mesh | undefined;
  <mesh ref={mesh} />` in Krate style, `useRef<THREE.Mesh>(null)` in React
  style, or a callback `ref={(mesh) => ...}`.
- **`onUpdate={(self) => ...}`** runs after the object's props change.

```tsx
<mesh position-y={1} castShadow material-color="tomato">
  <sphereGeometry args={[0.5, 32, 32]} />
</mesh>

<directionalLight castShadow position={[5, 5, 5]} shadow-mapSize={[2048, 2048]}>
  <orthographicCamera attach="shadow-camera" args={[-10, 10, 10, -10]} />
</directionalLight>

<primitive object={gltf.scene} position={[0, -1, 0]} />
```

## Events

Objects with event handlers are raycast against the pointer. Handlers receive
the three intersection plus the DOM event's fields:

```tsx
<mesh
  onClick={(e) => console.log(e.object, e.point, e.distance)}
  onContextMenu={(e) => ...}
  onDoubleClick={(e) => ...}
  onWheel={(e) => ...}
  onPointerUp={(e) => ...}
  onPointerDown={(e) => e.target.setPointerCapture(e.pointerId)}
  onPointerOver={(e) => ...}
  onPointerOut={(e) => ...}
  onPointerEnter={(e) => ...}
  onPointerLeave={(e) => ...}
  onPointerMove={(e) => ...}
  onPointerMissed={() => ...}
  onPointerCancel={(e) => ...}
  onLostPointerCapture={(e) => ...}
/>
```

Events bubble up through the object's ancestors; `e.stopPropagation()` stops
them, and also stops objects behind the hit object from receiving the event.
The event has `object` (what was hit), `eventObject` (whose handler runs),
`point`, `distance`, `face`, `uv`, `intersections`, `pointer`, `ray`,
`camera`, `unprojectedPoint`, `delta` (pixels moved since pointer down) and
`nativeEvent`. `onPointerMissed` runs on objects (and on `<Canvas>`) when a click
hits nothing. Pointer capture works through `e.target.setPointerCapture()`.

Custom event managers (`events`, `createEvents`), `eventSource` (for example
the page root, to keep receiving events under HTML overlays), `eventPrefix`,
and `state.setEvents({ enabled, priority, filter, compute })` work as in R3F.

## Scene primitives and hooks

These work in components rendered inside `<Canvas>` and throw elsewhere. Each
Krate primitive has a react-three-fiber hook with the same behavior:

| Krate style | React style | Does |
|-------------|-------------|------|
| `createFrame(fn, priority?)` | `useFrame(fn, priority?)` | Runs `fn` before every frame |
| `createThree(selector?)` | `useThree(selector?)` | Reads the root state (camera, size, gl, ...) |
| `createLoader(Loader, url)` | `useLoader(Loader, url)` | Loads and caches an asset, suspending while it loads |
| `createGraph(object)` | `useGraph(object)` | Maps an object tree's named nodes and materials |

The Krate primitives return accessors (call them to read) and take accessors
as inputs; the hooks return values, as in R3F. `useStore()` and
`useInstanceHandle()` work in both styles.

### createFrame and useFrame

```tsx
// Krate style
let mesh: THREE.Mesh | undefined;
const [speed, setSpeed] = createSignal(1);
const stop = createFrame((state, delta, xrFrame) => {
  if (mesh) mesh.rotation.y += delta * speed();
});

// React style
const ref = useRef<THREE.Mesh>(null);
useFrame((state, delta) => {
  ref.current!.rotation.y += delta;
});
```

The callback runs before every frame is rendered, until the component
unmounts. Signals and props read inside it are always current. `createFrame`
also returns a function that stops the callback early. A second argument sets
a priority: callbacks run in ascending order, and any positive priority takes
over rendering, so render yourself (`state.gl.render(state.scene,
state.camera)`) or with a composer. `createFrame` also takes the priority as an
accessor (`createFrame(fn, () => (postprocessing() ? 1 : 0))`) and moves the
callback when it changes.

### createThree and useThree

```tsx
// Krate style: accessors
const three = createThree();
const width = createThree((state) => state.size.width);
return <mesh scale={width() / 100} onClick={() => three().invalidate()} />;

// React style: values that stay current
const { camera, gl, scene, size, viewport } = useThree();
const width = useThree((state) => state.size.width);
```

Returns the root state, or the part a selector picks; it updates when that part
changes (pass an equality function as the second argument to compare it
differently). The state contains `gl`, `scene`, `camera`, `raycaster`,
`pointer`, `clock`, `size`, `viewport` (with `getCurrentViewport()`),
`performance`, `events`, `xr`, `controls`, `frameloop`, and the setters `set`,
`get`, `invalidate`, `advance`, `setSize`, `setDpr`, `setFrameloop`,
`setEvents`.

In a React-style module (one that imports from `react`), Krate reads
`useThree` as a value, exactly like R3F. In a Krate module, `useThree` returns
the same accessor as `createThree`, but is typed as the value; use
`createThree` there.

`useStore()` returns the store itself (`getState`, `setState`, `subscribe`) for
reads that should not update anything, such as inside a frame callback.

### createLoader and useLoader

```tsx
import { createSignal, Suspense } from "@krate/runtime";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";

// Krate style: the URL can be a signal
function Model(props: { url: string }) {
  const gltf = createLoader(GLTFLoader, () => props.url);
  return <primitive object={gltf().scene} />;
}

export default function Page() {
  const [url, setUrl] = createSignal("/robot.glb");
  return (
    <>
      <button onClick={() => setUrl("/rocket.glb")}>Rocket</button>
      <Canvas>
        <Suspense fallback={<mesh><boxGeometry /></mesh>}>
          <Model url={url()} />
        </Suspense>
      </Canvas>
    </>
  );
}
```

```tsx
// React style
import { Suspense } from "react";

function Model() {
  const gltf = useLoader(GLTFLoader, "/model.glb");
  return <primitive object={gltf.scene} />;
}
```

Loads with any three loader (a class or an instance), caches the result by
loader and URL, and suspends what reads it while loading. A `<Suspense>` inside
the scene shows its fallback meanwhile; without one, the content waits until
everything inside has loaded. Pass an array of URLs to load several at once, a
third argument to configure the loader (`(loader) => loader.setDRACOLoader(draco)`),
and a fourth for progress events. A GLTF result has `nodes`, `materials` and
`meshes` maps.

When the input of `createLoader` is an accessor, a new URL loads the new asset
(and suspends again while it loads). The accessor also reports progress
without suspending, which is what a frame callback or a loading label needs:
`gltf.loading`, `gltf.state` (`'loading'`, `'ready'` or `'error'`),
`gltf.error`, and `gltf.latest` (the asset, or `undefined` while loading).

`createLoader.preload(Loader, url)` (or `useLoader.preload`) starts loading
early, and `createLoader.clear(Loader, url)` drops a cached result. Both share
one cache.

### createGraph, useGraph and useInstanceHandle

`createGraph(object)` returns an accessor of `{ nodes, materials, meshes }` for
any object tree, for example a cloned GLTF scene; pass an accessor to follow a
changing object. `useGraph(object)` returns the map itself.
`useInstanceHandle(ref)` exposes the renderer's descriptor of an object (props,
parent, handlers); it is an escape hatch whose shape may change.

## A Krate-style scene

Signals on the page drive the scene: the buttons are plain HTML next to the
canvas, and the scene follows the signals they write.

```tsx
import { createSignal, Suspense } from "@krate/runtime";
import { Canvas, createFrame, createLoader, createThree } from "@krate/three";
import { TextureLoader, type Mesh } from "three";

function Planet(props: { speed: number; texture: string }) {
  let mesh: Mesh | undefined;
  const map = createLoader(TextureLoader, () => props.texture);
  const viewport = createThree((state) => state.viewport);
  createFrame((state, delta) => {
    if (mesh) mesh.rotation.y += delta * props.speed;
  });
  return (
    <mesh ref={mesh} scale={Math.min(viewport().width, viewport().height) / 4}>
      <sphereGeometry args={[1, 64, 64]} />
      <meshStandardMaterial map={map()} />
    </mesh>
  );
}

export default function Page() {
  const [speed, setSpeed] = createSignal(0.5);
  const [moons, setMoons] = createSignal<number[]>([]);
  const [texture, setTexture] = createSignal("/earth.jpg");
  return (
    <main>
      <button onClick={() => setSpeed(speed() * 2)}>Faster</button>
      <button onClick={() => setMoons([...moons(), moons().length])}>Add a moon</button>
      <button onClick={() => setTexture("/mars.jpg")}>Mars</button>
      <div style={{ height: "80vh" }}>
        <Canvas camera={{ position: [0, 0, 6] }}>
          <ambientLight intensity={0.3} />
          <directionalLight position={[5, 3, 5]} intensity={2} />
          <Suspense fallback={null}>
            <Planet speed={speed()} texture={texture()} />
          </Suspense>
          {moons().map((i) => (
            <mesh key={i} position={[2 + i * 0.6, 0, 0]}>
              <sphereGeometry args={[0.15]} />
              <meshStandardMaterial color="gray" />
            </mesh>
          ))}
        </Canvas>
      </div>
    </main>
  );
}
```

## extend

The `three` namespace is available by default. Register other classes, such as
the controls and objects in `three/examples`, with `extend`:

```tsx
import { createThree, extend } from "@krate/three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";

extend({ OrbitControls });

function Controls() {
  const three = createThree();
  return <orbitControls args={[three().camera, three().gl.domElement]} />;
}
```

`extend(Class)` with a single class returns a tag for it:
`const Orbit = extend(OrbitControls); <Orbit args={[camera, gl.domElement]} />`.
For type checking, add the element to `ThreeElements`:

```ts
import type { ThreeElement } from "@krate/three";

declare module "@krate/three" {
  interface ThreeElements {
    orbitControls: ThreeElement<typeof OrbitControls>;
  }
}
```

## Portals

`createPortal(children, object, state?)` renders children into another object,
such as an off-screen scene for a render target, with its own camera, events
and size layered over the canvas state. Hooks inside the portal see the layered
state.

```tsx
const scene = new THREE.Scene(); // components run once
return <>{createPortal(<mesh><boxGeometry /></mesh>, scene, { camera: virtualCamera })}</>;
```

## drei helpers: @krate/three/drei

`@krate/three/drei` has the [@react-three/drei](https://drei.docs.pmnd.rs)
helpers most scenes use, with drei's props and behavior. Imports from
`@react-three/drei` work with the module name changed:

```tsx
import { Environment, Lightformer, OrbitControls, useGLTF } from "@krate/three/drei";
import { MeshoptDecoder } from "three/examples/jsm/libs/meshopt_decoder.module.js";

function Car(props: { url: string }) {
  // useDraco and useMeshopt as in drei; the last argument configures the loader.
  const gltf = useGLTF(props.url, false, false, (loader) => loader.setMeshoptDecoder(MeshoptDecoder));
  return <primitive object={gltf.scene} />;
}

<Canvas frameloop="demand">
  <Environment resolution={128}>
    <Lightformer form="rect" intensity={2} position={[0, 5, 0]} scale={[10, 10, 1]} />
    <Lightformer form="ring" intensity={0.8} position={[0, 1, -6]} scale={6} />
  </Environment>
  <Suspense fallback={null}>
    <Car url="/car.glb" />
  </Suspense>
  <OrbitControls makeDefault enableDamping minDistance={2} maxDistance={20} />
</Canvas>
```

| Export | Does |
|--------|------|
| `OrbitControls` | three's `OrbitControls` on the scene camera. `makeDefault` sets `controls` in the root state; `onChange`, `onStart`, `onEnd`, `regress`, `keyEvents`, `camera` and `domElement` work as in drei, and every other prop is set on the controls (`minDistance`, `enablePan`, ...) |
| `Environment` | Renders its children (such as `Lightformer`s) into a cube map once (`frames`, default 1) and uses it as `scene.environment` (and the background with `background`); `map` uses a texture instead. `resolution`, `near`, `far`, `environmentIntensity`, `environmentRotation`, `backgroundBlurriness` (`blur`), `backgroundIntensity` and `backgroundRotation` as in drei |
| `Lightformer` | A double-sided, unlit shape (`form`: `rect`, `circle`, `ring`, `box`) whose color is `color` times `intensity`; without a `rotation` it faces `target` (the origin) |
| `useGLTF` | Loads a glTF with three's `GLTFLoader`, cached and suspending like `useLoader`, with the Draco (`useDraco`, from the gstatic CDN by default) and Meshopt (`useMeshopt`) decoders; `useGLTF.preload`, `useGLTF.clear` and `useGLTF.setDecoderPath` |

The classes come from `three/examples`, so the page bundles one copy of them
next to your `three`. `Environment`'s HDR `files`, `preset` and `ground` are not
supported, nor is the rest of drei; a scene that needs them keeps
`@react-three/fiber` and drei in a
[real-React island](/docs/guides/react-compatibility/#libraries-built-on-a-react-reconciler-real-react-islands).
`useGLTF` and its decoders are bundled only into pages that use it.

## In "use client" components

A `"use client"` component of a page that has server components (an async
page, or one under an async layout) runs as a Preact island, like other
React code there (see [React compatibility](/docs/guides/react-compatibility/)).
In that island the build resolves `@krate/three` and `@krate/three/drei` to
their island builds: the same API (React style), rendered by the island's
Preact. The scene then shares the island runtime and the React libraries
around it (a Radix menu next to the canvas is bundled once) instead of
shipping React for it. A scene error thrown inside `<Canvas>` reaches the error
boundary around it, as in R3F. The Krate-style `create*` primitives read Krate
signals and are not available in an island; use the hooks there.

## Compile-time optimizations

The compiler reads the scene you write, so it can do part of the work the
runtime would otherwise do on every page load and every frame. It optimizes the
parts of a `<Canvas>` it can prove safe and leaves the rest exactly as written,
on the runtime path described above. There is nothing to turn on, and no
warning when only part of a scene (or none of it) qualifies.

What it does for the parts that qualify:

- **Shared geometry and materials.** Identical `<boxGeometry args>` and
  `<meshStandardMaterial color roughness ...>` elements with constant props
  create one geometry and one material that every compiled mesh in the canvas
  uses, instead of one per mesh.
- **Static matrices.** A group or mesh whose own transform is constant gets its
  matrix computed at build time and `matrixAutoUpdate = false`, so three.js does
  not recompose it each frame. When every ancestor up to the scene is constant
  too (the subtree sits directly in the `<Canvas>`), its world matrix is also
  precomputed and `matrixWorldAutoUpdate = false`. `position`, `rotation` and
  `scale` still hold the values you wrote.
- **Instancing.** Two or more static meshes with the same geometry and material
  become one `THREE.InstancedMesh` (one draw call), written out or produced by
  `{LIST.map(...)}` over a module-level constant array. Meshes with a `name`, an
  event handler or a transparent material stay separate objects.
- **Direct writes for reactive transforms.** A reactive `position`, `rotation`
  or `scale` (`rotation={[0, angle(), 0]}`) compiles to an effect that sets the
  object directly, without diffing props. For a `.map()` over a constant array
  of meshes whose transform reads a signal, each item's effect writes its matrix
  into the `InstancedMesh` buffer in place, and only the changed range is
  uploaded.
- **Shader warm-up.** The scene's shaders are compiled with
  `renderer.compileAsync` (`renderer.compile` on older three) as soon as the
  scene is built, before the first frame.

A `<group>` or `<mesh>` is compiled only if everything about it is known at
build time:

- Only `position`, `rotation`, `scale`, `name`, `visible`, `castShadow`,
  `receiveShadow`, `renderOrder` and `frustumCulled` props, and (on meshes)
  pointer event handlers. Transform props may read signals; the others must be
  constants.
- Exactly one geometry (`boxGeometry`, `sphereGeometry`, `planeGeometry`,
  `cylinderGeometry`, `torusGeometry` or `circleGeometry`, with constant
  `args`) and one material (`meshStandardMaterial`, `meshPhysicalMaterial`,
  `meshBasicMaterial`, `meshLambertMaterial` or `meshPhongMaterial`) with
  constant scalar, color and boolean props.
- No `ref`, spread props, `attach`, `dispose`, `<primitive>`, maps or other
  non-constant material props, components (your own or drei's) inside it, or
  list expressions over signals. Lights, `OrbitControls` and the like are not
  compiled; they stay beside the compiled objects.

A mesh with a `ref` stays a normal element while its siblings are compiled.
Compiled meshes with handlers receive pointer events like any other (`onClick`,
`onPointerOver`, ...); because instancing changes the `instanceId` semantics,
a mesh with a handler is never instanced. `useFrame`, `useThree` and other
components in the same canvas work unchanged, and compiled objects live in the
same scene.

Compiled objects have no per-object reconciler instance, repeated meshes
without a `name` are instances of one object rather than separate objects, and
a static object's matrix is fixed: code that moves a compiled static object
(`mesh.position.x += 1`) has no effect unless it also sets
`matrixAutoUpdate = true`. Use `<Canvas compile={false}>` to keep the whole scene
on the runtime path, for example to compare behavior or when you move the
`scene` itself (the world matrices of a compiled subtree are frozen against an
untransformed scene).

## Loading a scene later

A page that imports a scene statically ships three.js and the engine in its
page script (about 790 KB, 205 KB gzipped, for a minimal scene). Two ways move
them into a chunk that is fetched separately.

**`lazy()`** keeps the canvas in the page's HTML and loads the scene as soon as
the page hydrates, without blocking the page script:

```tsx
// src/pages/index.tsx
import { lazy } from 'react';
import { createSignal, Suspense } from '@krate/runtime';

const Scene = lazy(() => import('../parts/scene').then((m) => ({ default: m.Scene })));

export default function Page() {
  const [color, setColor] = createSignal('red');
  return (
    <main>
      <button onClick={() => setColor('blue')}>{color()}</button>
      <Suspense fallback={<p>Loading the scene</p>}>
        <Scene color={color()} />
      </Suspense>
    </main>
  );
}
```

```tsx
// src/parts/scene.tsx
import { Canvas } from '@krate/three';

export function Scene(props: { color: string }) {
  return (
    <Canvas>
      <mesh>
        <boxGeometry />
        <meshBasicMaterial color={props.color} />
      </mesh>
    </Canvas>
  );
}
```

The page script is a few hundred bytes. `lazy-Scene.<hash>.js` holds the
scene, the engine and three.js; the page links it with
`<link rel="modulepreload">`, so it downloads while the page loads and runs
when the page hydrates. `color` stays reactive.

**`import()`** fetches the scene only when your code asks for it, for example
when the visitor scrolls to it or presses a button:

```tsx
// src/parts/panel.tsx
import { createSignal, onMount } from '@krate/runtime';

export function Panel() {
  const [color, setColor] = createSignal('red');
  let slot: HTMLDivElement | undefined;
  onMount(() => {
    const seen = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        seen.disconnect();
        import('./entry').then((m) => m.show(slot!, () => color()));
      }
    });
    seen.observe(slot!);
  });
  return (
    <section>
      <button onClick={() => setColor('blue')}>{color()}</button>
      <div ref={slot} style={{ height: '300px' }}></div>
    </section>
  );
}
```

```tsx
// src/parts/entry.tsx
import { mount } from '@krate/runtime';
import { Scene } from './scene';

export function show(el: HTMLElement, color: () => string) {
  mount(() => <Scene color={color()} />, el);
}
```

Nothing of three.js is requested until `import()` runs. The chunk
(`/chunks/entry-<hash>.js`) is compiled like page code and uses the page's
runtime, so the `color` signal of the page drives the material in the chunk.
Pass signals as functions (`() => color()`): a bare `color` is read at the
call.

Both ways need the page script itself to stay free of three.js:

- Import `@krate/three`, `@krate/three/drei` and `three` only from the modules
  behind the `lazy()` or the `import()`. A page or layout that also calls one
  of them keeps the package in the page script, and the chunk reads it from
  there (the scene still works, but nothing is saved).
- With `lazy()`, two lazy scenes on one page share one copy of three.js, which
  then stays in the page script. Put them in one lazy component, or use
  `import()`.

See [lazy() and import()](/docs/guides/react-compatibility/#suspense-lazy-use-and-transitions)
for the rules of both. `@krate/konva` scenes load the same way.

## Rendering on demand and by hand

- `frameloop="demand"` renders only after a change: an updated prop, a mounted
  or removed object, a resize, or a call to `invalidate()` (from
  `three().invalidate()` with `const three = createThree()`, `useThree((s) => s.invalidate)`, or the `invalidate` export, which invalidates
  every canvas).
- `frameloop="never"` renders only when you call `advance(timestamp)`.
- `addEffect`, `addAfterEffect` and `addTail` register global callbacks that
  run before every frame, after it, and when the loop stops.
- `performance.regress()` lowers `performance.current` to `min` for
  `debounce` ms, for adaptive quality while the camera moves.

## Without a component: createRoot

```ts
import { createRoot, events, extend } from "@krate/three";
import * as THREE from "three";

extend(THREE);
const root = createRoot(document.querySelector("canvas")!);
await root.configure({ events, camera: { position: [0, 0, 50] }, size: { width: 400, height: 300, top: 0, left: 0 } });
root.render(scene); // the scene: compiled children, or objects from createPortal
root.unmount();
```

`unmountComponentAtNode(canvas)` also tears a root down; `_roots` maps canvases
to roots.

## Other exports

`applyProps(object, props)` applies props with the rules above to any object.
`getRootState(object)` returns the root state of an object in a scene.
`dispose(object)` disposes an object and its disposable properties.
`buildGraph(object)` is `useGraph` without a component. `flushSync(fn)` applies
the state changes made by `fn` at once, and `act(fn)` (for tests) also waits for
pending mounts. The types (`ThreeElements`, `ThreeElement`, `ThreeEvent`,
`RootState`, `Vector3`, `Euler`, `Color`, ...) match R3F's, and are also available
under the `ReactThreeFiber` and `KrateThree` namespaces.

## Differences from react-three-fiber

- **There is no React reconciler.** `reconciler` is not exported, and libraries
  built on `@react-three/fiber` cannot be used inside a `@krate/three` canvas,
  except the drei helpers in [`@krate/three/drei`](#drei-helpers-kratethreedrei).
  Their building blocks are three classes you can `extend`. To use those
  libraries as they are, run `@react-three/fiber` itself in a
  [real-React island](/docs/guides/react-compatibility/#libraries-built-on-a-react-reconciler-real-react-islands),
  which ships React with the page.
- **Context crosses the canvas without a bridge.** The scene is compiled with
  the page, so providers around `<Canvas>` are visible inside it and stay live;
  R3F needs a context bridge for this.
- **DOM elements cannot be rendered in the scene.** Render HTML next to the
  `<Canvas>` (positioned over it) instead.
- **A zero-argument arrow written as a prop value is read as a value that
  changes.** `position={() => ...}` is not useful in either library; to pass a
  function as a property value (such as `raycast`), pass a named function
  (`raycast={meshBounds}`).
