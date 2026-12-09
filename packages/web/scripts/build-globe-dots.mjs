// Generates src/data/globe-land.json: a bitmask of which points of an
// equal-area grid fall on land, for the dotted globe on /why/.
//
//   node scripts/build-globe-dots.mjs <land-110m.json>
//
// The input is the Natural Earth 1:110m land layer as TopoJSON (public domain;
// the `world-atlas` npm package ships it as land-110m.json). The output is
// checked in, so this only needs to run again to change the grid.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const STEP = 2; // degrees between rows, and between dots on the equator
const input = process.argv[2];
if (!input) {
  console.error("usage: node scripts/build-globe-dots.mjs <land-110m.json>");
  process.exit(1);
}

const topo = JSON.parse(fs.readFileSync(input, "utf8"));
const { scale, translate } = topo.transform;
const arcs = topo.arcs.map((arc) => {
  let x = 0;
  let y = 0;
  return arc.map(([dx, dy]) => {
    x += dx;
    y += dy;
    return [x * scale[0] + translate[0], y * scale[1] + translate[1]];
  });
});
const ring = (indexes) =>
  indexes.flatMap((i, n) => {
    const pts = i < 0 ? arcs[~i].slice().reverse() : arcs[i];
    return n === 0 ? pts : pts.slice(1);
  });
const polygons = [];
const collect = (g) => {
  if (g.type === "GeometryCollection") g.geometries.forEach(collect);
  else if (g.type === "Polygon") polygons.push(g.arcs.map(ring));
  else if (g.type === "MultiPolygon") g.arcs.forEach((p) => polygons.push(p.map(ring)));
};
collect(topo.objects.land);

const boxes = polygons.map((rings) => {
  const xs = rings[0].map((p) => p[0]);
  const ys = rings[0].map((p) => p[1]);
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
});

function inRing(pts, x, y) {
  let inside = false;
  for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
    const [xi, yi] = pts[i];
    const [xj, yj] = pts[j];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside;
}

function isLand(lon, lat) {
  for (let p = 0; p < polygons.length; p++) {
    const b = boxes[p];
    if (lon < b[0] || lon > b[2] || lat < b[1] || lat > b[3]) continue;
    // Even-odd over the outer ring and its holes.
    let inside = false;
    for (const r of polygons[p]) if (inRing(r, lon, lat)) inside = !inside;
    if (inside) return true;
  }
  return false;
}

// Rows run south to north; each row has fewer dots toward the poles so the
// dots stay evenly spaced on the sphere. The page rebuilds the same grid.
const bits = [];
let land = 0;
for (let lat = -90 + STEP / 2; lat < 90; lat += STEP) {
  const count = Math.max(1, Math.round((360 / STEP) * Math.cos((lat * Math.PI) / 180)));
  for (let i = 0; i < count; i++) {
    const lon = -180 + ((i + 0.5) * 360) / count;
    const on = isLand(lon, lat);
    bits.push(on ? 1 : 0);
    if (on) land++;
  }
}
const bytes = new Uint8Array(Math.ceil(bits.length / 8));
bits.forEach((b, i) => {
  if (b) bytes[i >> 3] |= 1 << (i & 7);
});

const out = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src/data/globe-land.json");
fs.writeFileSync(
  out,
  JSON.stringify({ source: "Natural Earth 1:110m land (public domain)", step: STEP, land, bits: Buffer.from(bytes).toString("base64") }) + "\n",
);
console.log(`${bits.length} grid points, ${land} on land, ${fs.statSync(out).size} bytes`);
