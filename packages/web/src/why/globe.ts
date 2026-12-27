import land from "../data/globe-land.json";
import { cities, server } from "./data";

// The globe is drawn on a 2D canvas. A 3D library would weigh more than the
// rest of the page, on the page that is about sending less.
const RAD = Math.PI / 180;
const SIZE = 820;
const RADIUS = 318;
// How far beside the trip the globe is seen from.
const ASIDE = 24 * RAD;
const X = 410;
const Y = 370;

type Place = { lat: number; lon: number };
const locate = (place: string): Place => {
  const [lat, lon] = place.split(",").map(Number);
  return { lat, lon };
};
const home = locate(server.place);
const cityAt = (id: string) => locate(cities.find((c) => c.id === id)!.place);

let dots: Float32Array | undefined;
// The land points of the grid that scripts/build-globe-dots.mjs wrote, as
// points on a unit sphere.
function landDots() {
  if (dots) return dots;
  const bytes = atob(land.bits);
  const out: number[] = [];
  let bit = 0;
  for (let lat = -90 + land.step / 2; lat < 90; lat += land.step) {
    const count = Math.max(1, Math.round((360 / land.step) * Math.cos(lat * RAD)));
    for (let i = 0; i < count; i++, bit++) {
      if (bytes.charCodeAt(bit >> 3) & (1 << (bit & 7))) out.push(...onSphere({ lat, lon: -180 + ((i + 0.5) * 360) / count }));
    }
  }
  return (dots = new Float32Array(out));
}

function onSphere(p: Place) {
  const flat = Math.cos(p.lat * RAD);
  return [flat * Math.sin(p.lon * RAD), Math.sin(p.lat * RAD), flat * Math.cos(p.lon * RAD)];
}

// A point of the trip from the server, `t` from 0 to 1: along the great
// circle, lifted off the surface in between. The longer the trip, the higher.
function along(to: number[], t: number, lift: number) {
  const from = onSphere(home);
  const angle = Math.acos(Math.min(1, from[0] * to[0] + from[1] * to[1] + from[2] * to[2]));
  const a = Math.sin((1 - t) * angle) / Math.sin(angle);
  const b = Math.sin(t * angle) / Math.sin(angle);
  const height = 1 + Math.sin(t * Math.PI) * lift * angle;
  return from.map((v, i) => (v * a + to[i] * b) * height);
}

// Looks at the middle of the trip from the south side of its line, not from
// straight above, where a lifted line and a flat one look the same.
function view(id: string): Place {
  const from = onSphere(home);
  const to = onSphere(cityAt(id));
  const middle = along(to, 0.5, 0);
  let side = [from[1] * to[2] - from[2] * to[1], from[2] * to[0] - from[0] * to[2], from[0] * to[1] - from[1] * to[0]];
  const size = Math.hypot(...side) * (side[1] > 0 ? -1 : 1);
  side = side.map((v) => v / size);
  const [x, y, z] = middle.map((v, i) => v * Math.cos(ASIDE) + side[i] * Math.sin(ASIDE));
  return { lat: Math.asin(y) / RAD, lon: Math.atan2(x, z) / RAD };
}

export function createGlobe(canvas: HTMLCanvasElement, calm: boolean) {
  const ctx = canvas.getContext("2d");
  let at: Place | undefined;
  let id = "";
  let frame = 0;

  function draw() {
    if (!ctx || !at) return;
    const style = getComputedStyle(canvas);
    const color = (name: string) => style.getPropertyValue(name).trim();
    const cl = Math.cos(at.lon * RAD);
    const sl = Math.sin(at.lon * RAD);
    const ct = Math.cos(at.lat * RAD);
    const st = Math.sin(at.lat * RAD);
    const project = (x: number, y: number, z: number) => {
      const side = x * cl - z * sl;
      const depth = x * sl + z * cl;
      return [X + RADIUS * side, Y - RADIUS * (y * ct - depth * st), y * st + depth * ct];
    };

    ctx.clearRect(0, 0, SIZE, SIZE);
    const sea = ctx.createRadialGradient(320, 180, 15, X, Y - 5, RADIUS + 15);
    sea.addColorStop(0, color("--wy-sea-1"));
    sea.addColorStop(0.8, color("--wy-sea-2"));
    sea.addColorStop(1, color("--wy-sea-3"));
    ctx.fillStyle = sea;
    ctx.beginPath();
    ctx.arc(X, Y, RADIUS, 0, Math.PI * 2);
    ctx.fill();

    const points = landDots();
    ctx.fillStyle = color("--wy-land");
    ctx.beginPath();
    for (let i = 0; i < points.length; i += 3) {
      const [x, y, z] = project(points[i], points[i + 1], points[i + 2]);
      if (z <= 0) continue;
      const r = 1 + 3.3 * z;
      ctx.moveTo(x + r, y);
      ctx.arc(x, y, r, 0, Math.PI * 2);
    }
    ctx.fill();

    const ink = color("--color-fg");
    const to = onSphere(cityAt(id));
    const steps = 96;
    const path = Array.from({ length: steps + 1 }, (_, i) => {
      const [x, y, z] = along(to, i / steps, 0.14);
      return project(x, y, z);
    });
    // The far side of the globe hides what is behind it.
    const hidden = ([x, y, depth]: number[]) => depth < 0 && Math.hypot(x - X, y - Y) < RADIUS;
    ctx.lineCap = "round";
    ctx.strokeStyle = ink;
    ctx.lineWidth = 3;
    ctx.beginPath();
    path.forEach((p, i) => {
      if (hidden(p)) return;
      if (i === 0 || hidden(path[i - 1])) ctx.moveTo(p[0], p[1]);
      else ctx.lineTo(p[0], p[1]);
    });
    ctx.stroke();
    // The server is a ring, the visitor a dot.
    for (const [end, r] of [[path[0], 7], [path[steps], 8]] as const) {
      if (hidden(end)) continue;
      ctx.beginPath();
      ctx.arc(end[0], end[1], r, 0, Math.PI * 2);
      ctx.fillStyle = end === path[0] ? color("--wy-sea-2") : ink;
      ctx.fill();
      ctx.stroke();
    }
  }

  function show(next: string) {
    cancelAnimationFrame(frame);
    const from = at;
    const to = view(next);
    id = next;
    if (!from || calm) {
      at = to;
      draw();
      return;
    }
    const turn = ((((to.lon - from.lon) % 360) + 540) % 360) - 180;
    const start = performance.now();
    const tick = (now: number) => {
      const t = Math.min(1, Math.max(0, now - start) / 700);
      const k = 1 - (1 - t) ** 4;
      at = { lat: from.lat + (to.lat - from.lat) * k, lon: from.lon + turn * k };
      draw();
      if (t < 1) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
  }

  return { show, draw, stop: () => cancelAnimationFrame(frame) };
}
