// Generates the benchmarks docs page, and the scores and chart of the root
// README.md (.github/assets), from packages/web/src/data/benchmarks.json, which
// `node packages/benchmark/src/run.mjs publish` writes after a full run. Also
// generates the page-load docs page from migration-pageload.json, the run
// that `node packages/benchmark/src/pageload.mjs` wrote.
// Also generates the agent eval page from agent-eval.json (see
// packages/benchmark/agent-eval). --check fails when any output is stale.
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { agentEvalPage } from "./agent-eval-page.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const source = path.join(root, "packages/web/src/data/benchmarks.json");
const target = path.join(root, "packages/web/src/content/docs/guides/benchmarks.md");
const pageloadSource = path.join(root, "packages/web/src/data/migration-pageload.json");
const pageloadTarget = path.join(root, "packages/web/src/content/docs/guides/migration-page-load.md");
const readme = path.join(root, "README.md");
const check = process.argv.includes("--check");
const syncCharts = process.argv.includes("--charts");
const START = "<!-- benchmarks:start -->";
const END = "<!-- benchmarks:end -->";

const data = JSON.parse(fs.readFileSync(source, "utf8"));

const num = (n) => Math.round(n).toLocaleString("en-US");

function ms(n) {
  if (n == null) return "-";
  return n < 1000 ? `${Math.round(n)} ms` : `${(n / 1000).toFixed(2)} s`;
}

function bytes(n) {
  if (n == null) return "-";
  const units = ["B", "KB", "MB", "GB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}

function table(head, align, rows) {
  const out = [`| ${head.join(" | ")} |`, `|${align.map((a) => (a === "r" ? "---:" : "---")).join("|")}|`];
  for (const r of rows) out.push(`| ${r.join(" | ")} |`);
  return out.join("\n");
}

const m = data.meta;
const date = m.date.slice(0, 10);
const byRps = (a, b) => b.rps - a.rps;

const build = table(
  ["Framework", "Version", "Median", "Best", "Output", "JS loaded by the page (gzip)", "Emitted client JS (gzip, everything)"],
  ["l", "l", "r", "r", "r", "r", "r"],
  [...data.build]
    .sort((a, b) => a.medianMs - b.medianMs)
    .map((r) => [
      r.id === "krate" ? `**${r.name}**` : r.name,
      `${r.version ?? "-"}${r.bundler ? ` (${r.bundler})` : ""}`,
      ms(r.medianMs),
      ms(r.bestMs),
      bytes(r.outputBytes),
      r.id === "krate" ? `**${bytes(r.pageJsGzipBytes)}**` : bytes(r.pageJsGzipBytes),
      bytes(r.clientJsGzipBytes),
    ]),
);

// Krate's rows first (Go, then TS on node, then TS on the embedded engine), then Next.js,
// then the bare-server baselines. Unknown ids sort last by throughput.
const apiOrder = ["krate-go", "krate-go-serve", "krate-ts-node-8", "krate-ts-node", "krate-ts", "krate-ts-scriptc", "nextjs", "node-http", "go-nethttp"];
const apiRank = (r) => (apiOrder.includes(r.id) ? apiOrder.indexOf(r.id) : apiOrder.length);
const byApiOrder = (a, b) => apiRank(a) - apiRank(b) || byRps(a, b);

const api = table(
  ["Server", "Requests/s", "p50", "p99", "Errors"],
  ["l", "r", "r", "r", "r"],
  [...data.api].sort(byApiOrder).map((r) => [r.name, num(r.rps), `${r.p50} ms`, `${r.p99} ms`, String(r.errors)]),
);

// Present only in a run that had scriptc installed (the target is optional).
const scriptcNote = data.api.some((r) => r.id === "krate-ts-scriptc")
  ? `- **Krate - TS API route (scriptc, experimental)** sets \`ssr.apiRuntime: "scriptc"\`: the same
  route compiled to a native executable that \`krate serve\` runs as a sidecar.
`
  : "";

const apiAdvice = "By default, API routes run in one Node worker. The Opon row opts into the embedded engine. The eight-worker row uses Node clustering.";

const levels = data.ssrMeta?.connectionsList?.length ? data.ssrMeta.connectionsList : [...new Set(data.ssr.map((r) => r.connections))];
const ssrIds = [...new Set(data.ssr.map((r) => r.id))];
const ssr = table(
  ["Target", "Renderer", ...levels.map((l) => `${l} conn`)],
  ["l", "l", ...levels.map(() => "r")],
  ssrIds.map((id) => {
    const rows = data.ssr.filter((r) => r.id === id);
    const first = rows[0];
    const renderer = first.sidecar === "opon" ? "Opon in process" : first.impl === "go" ? "Go host" : `${first.sidecar ?? "node"} SSR sidecar`;
    return [first.name, renderer, ...levels.map((l) => {
      const r = rows.find((x) => x.connections === l);
      return r ? `${num(r.rps)} req/s` : "-";
    })];
  }),
);

const nextRow = data.build.find((r) => r.id === "nextjs");
const nextBundlerNote = nextRow?.bundler ? `${nextRow.bundler}, the default for this version` : "its default bundler";
const loadSentence =
  m.loadAverageStart != null
    ? `The 1-minute load average on the machine was ${m.loadAverageStart} when the run started and ${m.loadAverageEnd ?? "-"} when it ended, on ${m.cpus} CPUs; the machine is shared, so treat small differences as noise.`
    : "";
const toolchain = [`Node ${m.node}`, m.rust ? m.rust.replace(/^rustc\s+/, "Rust ").split(" ")[0] + " " + (m.rust.split(" ")[1] ?? "") : null, `Go ${m.go.replace(/^go/, "")}`, m.bun ? `Bun ${m.bun}` : null].filter(Boolean).join(", ");

function extraMeasurements() {
  const file = path.join(root, "packages/web/src/data/browser-benchmarks.json");
  if (!fs.existsSync(file)) return "";
  const { mobile, graphics } = JSON.parse(fs.readFileSync(file, "utf8"));
  const profile = mobile.profiles[0];
  const rows = mobile.apps[0].pages[0].results;
  const sections = [
    "## Mobile page load",
    "Krate " + mobile.meta.krate + " and Next.js " + mobile.next + " served the counter on " + mobile.meta.platform +
      " (" + mobile.meta.cpuModel.trim() + "). Median of " + mobile.meta.runs + " cold loads in Chromium " + mobile.meta.chromium +
      " on " + mobile.meta.date + ". The servers took turns after one warm-up each. The mobile profile applies " +
      profile.rttMs + " ms round-trip latency, " + profile.downKbps + " Kbit/s download and " + profile.cpuSlowdown + "× CPU slowdown.",
    table(["Server", "First contentful paint", "Largest contentful paint", "Last response", "Blocking time"], ["l","r","r","r","r"],
      Object.entries(rows).map(([id, values]) => {
        const row = values[profile.id];
        return [id === "krate" ? "Krate" : "Next.js", ms(row.fcpMs), ms(row.lcpMs), ms(row.fullyLoadedMs), ms(row.blockingMs)];
      })),
    "Last response measures the end of network activity. Blocking time counts the part of each main-thread task over 50 ms after first paint. Run `node src/counter-load.mjs` in the benchmark package after the framework suite.",
    "## 3D rendering",
    "The same 1280 × 720 scene contains 1,000 boxes, four additional meshes, a ground plane and a ring of 100 spheres. The ring moves in the animated case. Each row is the median of " +
      graphics.runs + " fresh Chromium " + graphics.chromium + " sessions on " + graphics.os + " (" + graphics.cpu.trim() + "), commit `" + graphics.commit + "`. " +
      "The test uses SwiftShader software rendering. Frame rate here measures animation callbacks on this CPU, not displayed frames on a hardware GPU.",
    table(["Renderer", "Scene", "First frame", "Callbacks/s", "Script per frame", "JS heap after GC"], ["l","l","r","r","r","r"],
      graphics.rows.map(r => [r.name, r.scene, ms(r.firstFrameMs), r.fps.toFixed(1), r.scriptMs.toFixed(2) + " ms", r.heap.toFixed(1) + " MiB"])),
    "The JS heap excludes WebAssembly memory. Filament also used " + graphics.wasm.toFixed(1) + " MiB of WebAssembly memory in the animated scene. " +
      "After at least " + graphics.warmup + " warm-up frames and two seconds, the harness samples at least " + graphics.frames +
      " frames and five seconds. [Scene and measurement code](https://github.com/kratejs/krate/tree/dev/packages/benchmark/3d).",
  ];
  return sections.join("\n\n") + "\n\n";
}

const page = `---
title: Framework benchmarks
order: 22
description: Cold build time, client JavaScript, API route throughput and runtime-component SSR throughput for Krate against Next.js, Vite, Astro, SvelteKit and Remix.
---

# Framework benchmarks

<!-- Generated by scripts/sync-benchmarks.mjs from packages/web/src/data/benchmarks.json. Do not edit by hand. -->

Measured ${date}${m.commit ? ` at commit \`${m.commit}\`` : ""} on ${m.os} ${m.arch}, ${m.cpus} CPUs${m.model ? ` (${m.model.trim()})` : ""}; ${toolchain}.
${loadSentence}
The harness and every fixture live in
[\`packages/benchmark\`](https://github.com/kratejs/krate/tree/main/packages/benchmark).
Absolute numbers depend on the machine; read them as relative comparisons and
re-run them on your own hardware.

## Build time

A cold production build of one page: a reactive counter and a 100-item list.
Each build starts with no output directory and no build cache; the median of
${data.buildMeta?.runs ?? 3} runs is reported.

${build}

- **JS loaded by the page** is what a visitor downloads on first load of the
  page. After each build the harness serves the result (static files for Krate,
  Vite, Astro and SvelteKit; \`next start\` for Next.js; \`remix-serve\` for Remix),
  loads \`/\` cold in headless Chromium with the cache off, records every
  JavaScript response, and gzips each body at level 9. The figure is the median of
  3 loads after one warm-up. It includes scripts the page requests, module preloads and
  everything they import, and excludes chunks the page never requests. The counter
  is clicked afterwards to confirm the page hydrated; that click is not counted.
  Gzip is applied by the harness, so the numbers do not depend on a server's
  compression settings.
- **Emitted client JS** is the gzip size of every JavaScript file the build wrote
  for the browser (Krate: \`dist\` without \`dist/.krate\`; Next.js: \`.next/static\`;
  Remix: \`build/client\`; the others: the whole output directory). It includes
  chunks for routes and features this page never requests, so it overstates what
  a visitor downloads and is shown only for completeness.
- Next.js is the version in the table, built with its default bundler (${nextBundlerNote}).
  The fixture pins that version in its own \`package-lock.json\`.
- Krate is built from this checkout's compiler and runtime; the other
  frameworks come from npm at the versions shown. Krate's page ships a hydration
  runtime; pages with no interactive islands ship no JavaScript at all.

## API route throughput

\`GET /api/json\` returning \`{"message":"hello","id":42}\`, ${data.apiMeta?.connections ?? 32}
keep-alive connections for ${Math.round((data.apiMeta?.durationMs ?? 5000) / 1000)} s after a warm-up, driven by autocannon
with ${data.apiMeta?.clientWorkers ?? 1} client worker threads. Client and server share this machine, so the client can limit throughput.
The server processes behind each row are stated in its name. The rows are not all the
same shape, so read the notes under the table before comparing two of them.

${api}

${apiAdvice}

- **Krate - Go API route (sidecar, direct)** is the compiled Go sidecar,
  load-tested directly. It bypasses \`krate serve\`, so it is closer to a bare Go
  server than to what a visitor's request goes through. It is an upper bound.
- **Krate - Go API route via krate serve** is the normal path: the request goes
  to \`krate serve\`, which proxies it to the same Go sidecar. This is the row to
  compare with the other frameworks.
- **Krate - TS API route (node, 1 worker, default)** sets \`ssr.apiRuntime: "node"\`
  and leaves \`ssr.nodeWorkers\` at its default of 1: one Node API worker behind
  \`krate serve\`. This is the like-for-like row against a single \`next start\`.
- **Krate - TS API route (node, 8 workers)** sets \`ssr.nodeWorkers: 8\`: eight Node
  API workers behind \`krate serve\`. It shows how the route scales with processes;
  it is not comparable with a single-process server.
- **Krate - TS API route (Opon, inside the server)** sets \`ssr.apiRuntime: "opon"\`.
  The Rust server runs the route in [Opon](/docs/features/api-routes/#running-routes-inside-the-server-opon)
  without a separate Node worker.
- **Next.js - route handler (1 next start process)** is one \`next start\` process.
  Next.js was not clustered or put behind a load balancer here, so it is a single
  process, like the 1-worker Krate rows.
${scriptcNote}- Node \`http\` and Go \`net/http\` are bare servers with no framework, as upper
  bounds.

## Runtime component SSR

A streaming page whose only dynamic content is one
[runtime-tier component](/docs/core-concepts/component-tiers/), served by
\`krate serve\`. The same TSX component runs inside the server with Opon or on a clustered Node or Bun sidecar. The harness verifies the last of 50 rendered rows before timing each server. Each test runs for ${data.ssrMeta.durationMs / 1000} seconds after warm-up. The default renderer limit is the CPU count capped at eight.

${ssr}

${extraMeasurements()}## Run it yourself

\`\`\`bash
pnpm build                                   # the SSR fixtures use the checkout's @krate/runtime
cd packages/benchmark
node src/run.mjs all                         # build + api + ssr; writes results/latest.md
node src/run.mjs publish                     # copy the run into packages/web (this page)
\`\`\`

\`--filter <id>\`, \`--runs\`, \`--duration\`, \`--connections\` and \`--client-workers\`
are described in the
[harness README](https://github.com/kratejs/krate/tree/main/packages/benchmark#options).
For desktop apps, see the [Krate Native benchmarks](/docs/native/benchmarks/).
For real apps moved from Next.js, see [Page load on migrated apps](/docs/guides/migration-page-load/).
For how well coding agents do the same tasks in Krate and in Next.js, see the [Agent eval](/docs/guides/agent-eval/).
`;

const pick = (rows, id) => rows.find((r) => r.id === id);
const kBuild = pick(data.build, "krate");
const others = data.build.filter((r) => r.id !== "krate").sort((a, b) => a.medianMs - b.medianMs);
const apiRow = (id) => pick(data.api, id);
const ssrRow = (id) => data.ssr.find((r) => r.id === id && r.connections === levels[0]);
const cold = [kBuild, ...others];
const block = `${START}
<!-- Generated by scripts/sync-benchmarks.mjs from packages/web/src/data/benchmarks.json. -->

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/benchmarks-dark.svg">
  <img src=".github/assets/benchmarks-light.svg" width="760" alt="Cold build of a counter page: ${cold.map((r) => `${r.name} ${ms(r.medianMs)}`).join(", ")}">
</picture>

Measured ${date} on ${m.os} ${m.arch} with ${m.cpus} CPUs. [Method and full tables](https://krate.js.org/docs/guides/benchmarks/)

<details>
<summary><b>The numbers, and server speed</b></summary>

| Cold build, counter page | Median | JS loaded by the page (gzip) |
|---|---:|---:|
${cold.map((r) => `| ${r.name}${r === kBuild ? "" : ` ${r.version}`} | ${ms(r.medianMs)} | ${bytes(r.pageJsGzipBytes)} |`).join("\n")}

| \`GET /api/json\`, ${data.apiMeta?.connections ?? 32} connections | Requests/s |
|---|---:|
${["krate-go-serve", "krate-ts-node", "krate-ts-node-8", "nextjs"].map(apiRow).filter(Boolean).sort(byApiOrder).map((r) => `| ${r.name} | ${num(r.rps)} |`).join("\n")}

| Runtime component SSR, ${levels[0]} connections | Requests/s |
|---|---:|
${ssrIds.map(ssrRow).filter(Boolean).map((r) => `| ${r.name} | ${num(r.rps)} |`).join("\n")}

</details>
${END}`;

/** The build chart of the main README. An image there has no web fonts and no CSS of the page. */
function chart({ text, faint, bar, accent }) {
  const top = 46;
  const row = 30;
  const left = 110;
  const widest = 480;
  const height = top + cold.length * row + 8;
  const slowest = Math.max(...cold.map((r) => r.medianMs));
  const rows = cold.map((r, i) => {
    const y = top + i * row;
    const w = Math.max(3, (r.medianMs / slowest) * widest);
    const own = r === kBuild;
    const bold = own ? ' font-weight="600"' : "";
    return `  <text x="0" y="${y + 14}"${bold}>${r.name}</text>
  <rect x="${left}" y="${y + 2}" width="${w.toFixed(1)}" height="16" rx="3" fill="${own ? accent : bar}"/>
  <text x="${(left + w + 8).toFixed(1)}" y="${y + 14}"${bold}>${ms(r.medianMs)}</text>
  <text x="760" y="${y + 14}" text-anchor="end" fill="${own ? text : faint}"${bold}>${bytes(r.pageJsGzipBytes)}</text>`;
  });
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 760 ${height}" width="760" height="${height}" font-family="-apple-system, BlinkMacSystemFont, 'Segoe UI', 'Noto Sans', Helvetica, Arial, sans-serif" font-size="14" fill="${text}">
  <title>Cold build of a counter page</title>
  <text x="0" y="18" font-weight="600">Cold build of a counter page</text>
  <text x="760" y="18" text-anchor="end" fill="${faint}">JavaScript on the page</text>
${rows.join("\n")}
</svg>
`;
}
const charts = [
  [path.join(root, ".github/assets/benchmarks-light.svg"), chart({ text: "#1f2328", faint: "#59636e", bar: "#d1d9e0", accent: "#fa7814" })],
  [path.join(root, ".github/assets/benchmarks-dark.svg"), chart({ text: "#f0f6fc", faint: "#9198a1", bar: "#3d444d", accent: "#fa7814" })],
];

const readmeText = fs.readFileSync(readme, "utf8");
const a = readmeText.indexOf(START);
const b = readmeText.indexOf(END);
if (a === -1 || b < a) {
  console.error(`README.md has no ${START} ... ${END} block`);
  process.exit(1);
}
const readmeNext = readmeText.slice(0, a) + block + readmeText.slice(b + END.length);

// Page load on migrated apps: the run that packages/benchmark/src/pageload.mjs
// wrote, published as packages/web/src/data/migration-pageload.json.
const load = JSON.parse(fs.readFileSync(pageloadSource, "utf8"));
const lm = load.meta;
const secs = (n) => (n == null ? "-" : `${(n / 1000).toFixed(2)} s`);
const kb = (n) => (n == null ? "-" : `${Math.round(n / 1024)} KB`);
const pair = (a, b, f) => `${f(a)} / ${f(b)}`;
const standard = load.profiles.find((p) => p.id === "lighthouse-mobile") ?? load.profiles[0];
const cityProfiles = load.profiles.filter((p) => typeof p.lat === "number");
const migratedApps = load.apps.filter((a) => !a.native && !a.signedIn);

const appsTable = table(
  ["App", "Source", "Next.js", "Files edited by hand"],
  ["l", "l", "l", "r"],
  migratedApps.map((a) => [
    a.kind,
    `[${a.repo}](https://github.com/${a.repo}/tree/${a.commit}) at \`${a.commit}\``,
    a.nextVersion ?? "-",
    a.changes == null ? "-" : String(a.changes),
  ]),
);

const standardTable = table(
  ["Entry", "Page", "First paint", "Main content (LCP)", "Fully loaded", "Blocking", "Transferred", "JavaScript", "Requests"],
  ["l", "l", "r", "r", "r", "r", "r", "r", "r"],
  load.apps.flatMap((a) =>
    a.pages.map((p) => {
      const n = p.results.next[standard.id];
      const k = p.results.krate[standard.id];
      return [
        a.name,
        `\`${p.path}\``,
        pair(n.fcpMs, k.fcpMs, secs),
        pair(n.lcpMs, k.lcpMs, secs),
        pair(n.fullyLoadedMs, k.fullyLoadedMs, secs),
        pair(n.blockingMs, k.blockingMs, (v) => `${v} ms`),
        pair(n.bytes.total, k.bytes.total, kb),
        pair(n.bytes.js, k.bytes.js, kb),
        pair(n.requests, k.requests, String),
      ];
    }),
  ),
);

const cityTable = table(
  ["Entry", ...cityProfiles.map((c) => `${c.name} (${c.rttMs} ms)`)],
  ["l", ...cityProfiles.map(() => "r")],
  load.apps.map((a) => [
    a.name,
    ...cityProfiles.map((c) => {
      const n = a.pages[0].results.next[c.id];
      const k = a.pages[0].results.krate[c.id];
      return pair(n.fullyLoadedMs, k.fullyLoadedMs, secs);
    }),
  ]),
);

const la = lm.loadAverage;
const loadNote = la
  ? `- The machine was shared with other jobs during this run: its 1-minute load
  average was between ${la.min} and ${la.max} (mean ${la.mean}) on ${lm.cpus} CPUs. Absolute
  times are therefore higher than on an idle machine; compare the two
  columns of a row, not one run with another.`
  : `- Nothing else was running on the machine.`;

const pageloadPage = `---
title: Page load on migrated apps
order: 22
description: Page-load timings of five public Next.js apps against their Krate migrations, with the method and how to run the harness on your own app.
---

# Page load on migrated apps

<!-- Generated by scripts/sync-benchmarks.mjs from packages/web/src/data/migration-pageload.json. Do not edit by hand. -->

The same pages of five public Next.js apps, served by the original Next.js
production build and by the app after \`krate migrate nextjs\`, loaded in a
throttled browser. Every cell below is **Next.js / Krate**. These are the
figures behind [Why use Krate?](/why/).

> **Historical comparison.** These migrations used the versions below. See [Framework benchmarks](/docs/guides/benchmarks/) for the current compiler and Opon measurements.

Measured ${lm.date} with Krate ${lm.krate}${lm.migratedWith && lm.migratedWith !== lm.krate ? ` (the apps were migrated with ${lm.migratedWith} and rebuilt with ${lm.krate})` : ""} on ${lm.platform}, ${lm.cpus} CPUs (${String(lm.cpuModel).trim()}); Node ${lm.node}, Chromium ${lm.chromium}; median of ${lm.runs} loads.

## The apps

${appsTable}

Each app is pinned to the commit shown. The Next.js side is that commit, built
with its own build script and served with \`next start\`. The Krate side is the
same commit after \`krate migrate nextjs --apply\`, plus the hand edits the
migration needed (the last column counts the files), built with \`krate build\`
and served with \`krate start\`. The edits were made to keep each page's
content identical to the original: for example the fonts the original
self-hosts were copied over by hand. Two extra entries measure pages behind a
login (the same session on both sides), and one measures the benchmark fixture
page from [Framework benchmarks](/docs/guides/benchmarks/), written natively for
each tool.

## Method

- Both servers run on the machine that runs the browser, one app at a time.
  Within each profile the two servers take turns and the order flips every
  run, so anything else the machine is doing falls on both alike.
${loadNote}
- Each load uses a new headless Chromium context with the cache disabled and a
  412 x 823 mobile viewport, after one discarded warm-up load per server.
- Network and CPU are throttled through the DevTools protocol. The standard
  profile is Lighthouse's mobile preset: ${standard.rttMs} ms round trip,
  ${(standard.downKbps / 1000).toFixed(1)} Mbps down, ${(standard.upKbps / 1000).toFixed(2)} Mbps up, CPU slowed ${standard.cpuSlowdown}x.
  The city profiles keep that throughput and CPU and set the round trip to a
  published measurement between Washington DC and the city
  ([WonderNetwork](https://wondernetwork.com/pings/Washington)).
- **First paint** is first contentful paint. **Main content** is largest
  contentful paint, the last entry the browser reports. **Fully loaded** is
  when the last request finished, after one second without network activity.
  **Blocking** is the part of each long task past 50 ms, after first paint.
  **Transferred** and **JavaScript** are bytes over the wire.
- Before timing, both sides of every page were checked to return 200 and to
  show the same text once hydrated.

What these numbers are not:

- DevTools throttling adds the round trip to each request after its headers
  arrive. It does not model DNS, TCP or TLS setup, which would add the same
  delay to both sides, and the browser's time to first byte does not include
  it, so that metric is not reported.
- There is no CDN. One in front of either server would shorten the trip for
  static pages on both sides.
- Requests to other hosts (an analytics script, a font) were blocked on the
  two apps that make them, on both sides.
- One machine, one browser, one connection profile per row. Your visitors
  will differ; run the harness on your own pages.

## Results on the standard profile

${standardTable}

## Fully loaded, by visitor city

The first page of each entry, with the round trip to each city.

${cityTable}

## Run it on your own app

\`\`\`bash
# In the original app:   next build && next start -p 3001
# In a copy of it:       krate migrate nextjs --apply && krate build && krate start --port 3002
cd packages/benchmark
node src/pageload.mjs --config pageload.example.json --out results/pageload.json --runs 5
\`\`\`

The config format and what each profile field means are in the
[harness README](https://github.com/kratejs/krate/tree/main/packages/benchmark#page-load-on-migrated-apps).
`;

// The part of the run that the /why/ page replays: small enough to send to a
// browser. Places are text, "latitude,longitude": the page needs them only to
// draw the globe.
const whyTarget = path.join(root, "packages/web/src/data/why.json");
function whyData(run) {
  const migrated = run.apps.filter((a) => !a.native && !a.signedIn);
  const place = (p) => `${p.lat},${p.lon}`;
  const { date, krate, migratedWith, runs } = run.meta;
  const times = (results) =>
    Object.fromEntries(
      run.profiles.map(({ id }) => {
        const { fcpMs, lcpMs, fullyLoadedMs, blockingMs } = results[id];
        return [id, { fcpMs, lcpMs, fullyLoadedMs, blockingMs }];
      }),
    );
  const bytes = (results) => ({ total: results["lighthouse-mobile"].bytes.total, js: results["lighthouse-mobile"].bytes.js });
  return {
    meta: { date, krate, migratedWith, runs },
    server: { name: run.server.name, place: place(run.server) },
    cities: run.profiles.filter((p) => typeof p.lat === "number").map((p) => ({ id: p.id, name: p.name, place: place(p) })),
    sites: migrated.map(({ id, name, kind, repo, commit, changes, pages: [{ results }] }) => ({
      id, name, kind, repo, commit, changes,
      next: { times: times(results.next), bytes: bytes(results.next) },
      krate: { times: times(results.krate), bytes: bytes(results.krate) },
    })),
  };
}

const agentEvalSource = path.join(root, "packages/web/src/data/agent-eval.json");
const agentEvalTarget = path.join(root, "packages/web/src/content/docs/guides/agent-eval.md");
const outputs = [
  [target, page],
  ...(fs.existsSync(agentEvalSource) ? [[agentEvalTarget, agentEvalPage(JSON.parse(fs.readFileSync(agentEvalSource, "utf8")))]] : []),
  [whyTarget, JSON.stringify(whyData(JSON.parse(fs.readFileSync(pageloadSource, "utf8"))), null, 1) + "\n"],
  [pageloadTarget, pageloadPage],
  [readme, readmeNext],
  ...(syncCharts ? charts : []),
];
let stale = false;
for (const [file, text] of outputs) {
  const current = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "";
  if (current === text) continue;
  if (check) {
    console.error(`${path.relative(root, file)} is stale; run node scripts/sync-benchmarks.mjs`);
    stale = true;
  } else {
    fs.writeFileSync(file, text);
    console.log(`wrote ${path.relative(root, file)}`);
  }
}
if (stale) process.exit(1);
