import land from "../data/globe-land.json";
import { cities, server } from "./data";

// The globe is drawn on a 2D canvas. A 3D library would weigh more than the
// rest of the page, on the page that is about sending less.
const RAD = Math.PI / 180;
const SIZE = 820;
const RADIUS = 318;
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

// The middle of the trip, the short way round.
function view(id: string): Place {
  const to = cityAt(id);
  let lon = to.lon;
  if (lon - home.lon > 180) lon -= 360;
  return { lat: (home.lat + to.lat) / 2, lon: (home.lon + lon) / 2 };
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

    const [ax, ay, az] = onSphere(home);
    const to = onSphere(cityAt(id));
    const [px, py] = project(ax, ay, az);
    const [qx, qy] = project(to[0], to[1], to[2]);
    const lift = Math.min(135, Math.hypot(qx - px, qy - py) * 0.55);
    ctx.strokeStyle = ctx.fillStyle = color("--color-fg");
    ctx.lineWidth = 3;
    ctx.beginPath();
    for (let i = 0; i <= 60; i++) {
      const k = i / 60;
      ctx.lineTo(px + (qx - px) * k, py + (qy - py) * k - Math.sin(k * Math.PI) * lift);
    }
    ctx.stroke();
    for (const [x, y] of [[px, py], [qx, qy]]) {
      ctx.beginPath();
      ctx.arc(x, y, 8, 0, Math.PI * 2);
      ctx.fill();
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
