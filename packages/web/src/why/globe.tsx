import { createSignal, createMemo, createEffect, onMount, onCleanup } from "@krate/runtime";
import { Canvas, createFrame } from "@krate/three";
import { BackSide, CatmullRomCurve3, Matrix4, Quaternion, Vector3, type Group, type InstancedMesh, type Mesh } from "three";
import land from "../data/globe-land.json";
import { cities, server } from "./data";

type Palette = { sea: string; rim: string; dot: string; city: string; server: string; accent: string };
const LIGHT: Palette = { sea: "#f5f5f5", rim: "#d4d4d4", dot: "#a3a3a3", city: "#525252", server: "#0a0a0a", accent: "#f97316" };

// Latitude and longitude to a point on the globe. Longitude 0 faces +Z.
function place(lat: number, lon: number, radius = 1): [number, number, number] {
  const a = (lat * Math.PI) / 180;
  const o = (lon * Math.PI) / 180;
  return [radius * Math.cos(a) * Math.sin(o), radius * Math.sin(a), radius * Math.cos(a) * Math.cos(o)];
}

// One flat dot per land point of the grid that scripts/build-globe-dots.mjs
// wrote, each turned to lie on the surface. One draw call for all of them.
function fillLand(mesh: InstancedMesh) {
  const bytes = Uint8Array.from(atob(land.bits), (c) => c.charCodeAt(0));
  const out = new Vector3(0, 0, 1);
  const at = new Vector3();
  const turn = new Quaternion();
  const size = new Vector3(1, 1, 1);
  const matrix = new Matrix4();
  let bit = 0;
  let n = 0;
  for (let lat = -90 + land.step / 2; lat < 90; lat += land.step) {
    const count = Math.max(1, Math.round((360 / land.step) * Math.cos((lat * Math.PI) / 180)));
    for (let i = 0; i < count; i++, bit++) {
      if (!(bytes[bit >> 3] & (1 << (bit & 7)))) continue;
      at.set(...place(lat, -180 + ((i + 0.5) * 360) / count, 1.004));
      turn.setFromUnitVectors(out, at.clone().normalize());
      mesh.setMatrixAt(n++, matrix.compose(at, turn, size));
    }
  }
  mesh.count = n;
  mesh.instanceMatrix.needsUpdate = true;
}

// The path a request takes: along the great circle, lifted off the surface
// in the middle so a long trip reads as a long arc.
function route(from: { lat: number; lon: number }, to: { lat: number; lon: number }) {
  const a = new Vector3(...place(from.lat, from.lon));
  const b = new Vector3(...place(to.lat, to.lon));
  const angle = a.angleTo(b);
  const points: Vector3[] = [];
  for (let i = 0; i <= 32; i++) {
    const t = i / 32;
    const p = a
      .clone()
      .multiplyScalar(Math.sin((1 - t) * angle))
      .add(b.clone().multiplyScalar(Math.sin(t * angle)))
      .normalize();
    points.push(p.multiplyScalar(1.012 + Math.sin(t * Math.PI) * angle * 0.11));
  }
  return new CatmullRomCurve3(points);
}

// The rotation that brings the middle of the trip in front of the camera.
function facing(a: { lat: number; lon: number }, b: { lat: number; lon: number }, into: Quaternion) {
  const mid = new Vector3(...place(a.lat, a.lon)).add(new Vector3(...place(b.lat, b.lon))).normalize();
  // Look from beside the middle of the trip, not straight down on it, so the
  // lifted route shows its curve: from the south for a northern trip.
  const middle = Math.asin(mid.y);
  const lat = middle + (middle > 0.45 ? -0.42 : 0.42);
  const lon = Math.atan2(mid.x, mid.z);
  const tilt = new Quaternion().setFromAxisAngle(new Vector3(1, 0, 0), lat);
  return into.copy(tilt).multiply(new Quaternion().setFromAxisAngle(new Vector3(0, 1, 0), -lon));
}

function Earth(props: { cityId: string; running: boolean; calm: boolean; palette: Palette; onPick: (id: string) => void }) {
  let globe: Group | undefined;
  const packets: Mesh[] = [];
  const target = new Quaternion();
  let settled = false;
  let travelled = 0;
  const [hover, setHover] = createSignal<string | null>(null);
  const city = createMemo(() => cities.find((c) => c.id === props.cityId)!);
  const path = createMemo(() => route(city(), server));

  createEffect(() => {
    facing(city(), server, target);
    settled = false;
  });
  createEffect(() => {
    document.body.style.cursor = hover() ? "pointer" : "";
  });

  createFrame((state, delta) => {
    if (!globe) return;
    const step = Math.min(delta, 0.05);
    let moving = false;
    if (!settled) {
      const left = globe.quaternion.angleTo(target);
      if (props.calm || left < 0.002) {
        globe.quaternion.copy(target);
        settled = true;
      } else {
        globe.quaternion.rotateTowards(target, Math.max(0.35, left * 3.5) * step);
      }
      moving = true;
    }
    if (props.running) {
      // Each dot makes the round trip in slow motion, eight times the real
      // latency, so a far visitor's requests visibly take longer.
      travelled += step * 1000;
      const lap = city().rttMs * 8;
      packets.forEach((dot, i) => {
        const u = (travelled / lap + i / packets.length) % 1;
        dot.position.copy(path().getPoint(u < 0.5 ? u * 2 : 2 - u * 2));
      });
      moving = true;
    }
    if (moving) state.invalidate();
  });

  return (
    <group ref={globe}>
      <mesh scale={1.008}>
        <sphereGeometry args={[1, 64, 48]} />
        <meshBasicMaterial color={props.palette.rim} side={BackSide} />
      </mesh>
      <mesh>
        <sphereGeometry args={[1, 64, 48]} />
        <meshBasicMaterial color={props.palette.sea} />
      </mesh>
      <instancedMesh ref={(mesh: InstancedMesh | null) => { if (mesh) fillLand(mesh); }} args={[undefined, undefined, land.land]}>
        <circleGeometry args={[0.0105, 8]} />
        <meshBasicMaterial color={props.palette.dot} />
      </instancedMesh>

      <mesh>
        <tubeGeometry args={[path(), 64, 0.006, 6, false]} />
        <meshBasicMaterial color={props.palette.accent} />
      </mesh>
      {[0, 1, 2].map((i) => (
        <mesh key={i} ref={(dot: Mesh | null) => { if (dot) packets[i] = dot; }} visible={props.running}>
          <sphereGeometry args={[0.02, 12, 8]} />
          <meshBasicMaterial color={props.palette.accent} />
        </mesh>
      ))}

      <mesh position={place(server.lat, server.lon, 1.01)}>
        <sphereGeometry args={[0.036, 20, 14]} />
        <meshBasicMaterial color={props.palette.server} />
      </mesh>
      {cities.map((c) => (
        <mesh
          key={c.id}
          position={place(c.lat, c.lon, 1.01)}
          scale={c.id === props.cityId ? 1.5 : hover() === c.id ? 1.3 : 1}
          onClick={(e) => (e.stopPropagation(), props.onPick(c.id))}
          onPointerOver={(e) => (e.stopPropagation(), setHover(c.id))}
          onPointerOut={() => setHover(null)}
        >
          <sphereGeometry args={[0.026, 16, 12]} />
          <meshBasicMaterial color={c.id === props.cityId ? props.palette.accent : props.palette.city} />
        </mesh>
      ))}
    </group>
  );
}

// A three.js scene written as JSX. The page's signals drive it: `cityId` turns
// the globe and redraws the route, `running` sends the requests along it, and
// clicking a city on the globe writes back through `onPick`.
export function Globe(props: { cityId: string; running: boolean; calm: boolean; onPick: (id: string) => void }) {
  let wrap: HTMLDivElement | undefined;
  const [palette, setPalette] = createSignal(LIGHT);

  onMount(() => {
    // The scene takes its colours from the page's theme tokens.
    const read = () => {
      if (!wrap || !wrap.isConnected) return;
      const style = getComputedStyle(wrap);
      const token = (name: keyof Palette) => style.getPropertyValue("--wy-globe-" + name).trim() || LIGHT[name];
      setPalette({ sea: token("sea"), rim: token("rim"), dot: token("dot"), city: token("city"), server: token("server"), accent: token("accent") });
    };
    read();
    const theme = new MutationObserver(read);
    theme.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    const scheme = window.matchMedia("(prefers-color-scheme: dark)");
    scheme.addEventListener("change", read);
    onCleanup(() => {
      theme.disconnect();
      scheme.removeEventListener("change", read);
    });
  });

  return (
    <div class="wy-globe" ref={wrap}>
      <Canvas flat frameloop="demand" dpr={[1, 2]} camera={{ position: [0, 0, 4.1], fov: 34 }} gl={{ alpha: true, antialias: true }} fallback={<p>A globe showing the route from the visitor to the server.</p>}>
        <Earth cityId={props.cityId} running={props.running} calm={props.calm} palette={palette()} onPick={props.onPick} />
      </Canvas>
    </div>
  );
}
