import { Code } from "@krate/components/code";
import { HeroTabs, Pipeline, BenchChart } from "../home/sections";
import { DemoTeasers } from "../home/panes";
import "../styles/demos.css";
import "../styles/home.css";
import benchmarks from "../data/benchmarks.json";

// Scores come from the published benchmark run (packages/benchmark, `publish`).
const krateBuild = benchmarks.build.find((r) => r.id === "krate")!;
const nextBuild = benchmarks.build.find((r) => r.id === "nextjs")!;
const goApi = benchmarks.api.find((r) => r.id === "krate-go-serve")!;
const kb = (n: number) => `${Math.round(n / 1024)} KB`;
const thousands = (n: number) => `${Math.round(n / 1000)}k`;
const buildTime = (n: number) => (n < 1000 ? `${Math.round(n)} ms` : `${(n / 1000).toFixed(1)} s`);

export default function Home() {
  return (
    <>
      <Head>
        <title>Krate - Go-native web framework</title>
        <meta name="description" content="Write React and Next.js. Ship no React. Static-first pages with SSR, ISR, streaming and PPR per route, compiled by one Go binary." />
      </Head>

      <section class="hero">
        <h1 class="hero-title">Write React and Next.js. Ship no React.</h1>
        <p class="hero-subtitle">
          Static-first: pages prerender to HTML by default, and any route can
          switch to SSR, ISR, streaming SSR or partial prerendering. One Go binary
          compiles it all, shipping a small signals runtime (about {kb(krateBuild.pageJsGzipBytes!)} gzipped
          for a counter page) instead of React. File-based routing, a CSS pipeline
          and a plugin system come with it, and you can drop into Go for
server components and API routes whenever you want.
        </p>
        <div class="hero-actions">
          <a class="btn btn-primary" href="/docs/">Read the docs</a>
          <a class="btn btn-secondary" href="/demos/">Live demos</a>
          <a class="btn btn-secondary" href="/playground/">Playground</a>
        </div>
        <HeroTabs />
      </section>

      <section class="section">
        <h2 class="section-title">From TSX to a few hundred bytes.</h2>
        <p class="section-lede">
          Step through what the compiler does to a counter. This is real output, built with the
          same compiler that runs in the <a href="/playground/">playground</a>.
        </p>
        <Pipeline />
      </section>

      <section class="features bento">
        <h2 class="sr-only">Features</h2>
        <a class="feature-card" href="/docs/core-concepts/reactivity/">
          <h3>React in, signals out</h3>
          <p>Most React components compile as written: <code>useState</code> and <code>useEffect</code> become signals and effects, with no React runtime. Use <code>createSignal</code>, <code>createEffect</code> and <code>createMemo</code> directly when you want the native API. Libraries that need React's reconciler, such as react-three-fiber, run as React islands.</p>
        </a>
        <a class="feature-card" href="/docs/core-concepts/rendering/">
          <h3>Static-first, not static-only</h3>
          <p>Every page pre-renders to static HTML by default. Switch a route to SSR, ISR or Suspense-based streaming, or add API routes and server actions, when it needs a server.</p>
        </a>
        <a class="feature-card" href="/docs/features/go-components/">
          <h3>Go components</h3>
          <p>Author server and runtime components in Go, importing any Go package. They compile into the same host binary as your API routes.</p>
        </a>
        <a class="feature-card" href="/docs/features/api-routes/">
          <h3>JS &amp; Go API routes</h3>
          <p>Write API routes in TypeScript or Go; both compile into the same <code>/api/*</code> namespace and one binary.</p>
        </a>
        <a class="feature-card" href="/docs/core-concepts/styling/">
          <h3>Full CSS pipeline</h3>
          <p>CSS Modules with FNV-32a scoping, Go-native Tailwind, minification and @import inlining.</p>
        </a>
        <a class="feature-card" href="/docs/features/plugins/">
          <h3>Plugin system</h3>
          <p>Native plugins compiled with Go, or plugins written in JavaScript, executed inside an embedded QuickJS runtime.</p>
        </a>
        <a class="feature-card" href="/docs/features/search/">
          <h3>WASM-powered search</h3>
          <p>Docs search with a build-time index served locally - zero server round-trips.</p>
        </a>
        <a class="feature-card" href="/docs/features/mcp/">
          <h3>Agent-native (MCP)</h3>
          <p>Drive the compiler from an AI agent over the Model Context Protocol with <code>krate mcp</code>.</p>
        </a>
      </section>

      <section class="section">
        <h2 class="section-title">See it run.</h2>
        <p class="section-lede">
          Eleven live demos, each with its source and a one-click link into the playground:
          reactivity you can watch, widgets that work without JavaScript, view transitions, a canvas and more.{" "}
          <a href="/demos/">Browse all demos</a>.
        </p>
        <DemoTeasers />
      </section>

      <section class="section">
        <h2 class="section-title">How Krate compares</h2>
        <p class="section-lede">
          A Go-native compiler with whole-program knowledge, a signal runtime,
          and a static-first default.
        </p>
        <div class="table-wrap" role="region" aria-label="Framework comparison" tabindex={0}>
          <table class="compare">
            <thead>
              <tr><th>Capability</th><th>Krate</th><th>Astro</th><th>Next.js</th></tr>
            </thead>
            <tbody>
              <tr><td>Compiler language</td><td>Go (custom lexer/parser)</td><td>Vite</td><td>SWC/Turbopack</td></tr>
              <tr><td>Client JS on a static page</td><td class="yes">None</td><td>Per-island</td><td>React runtime</td></tr>
              <tr><td>Write React components</td><td>Most compile as written; React packages run as islands</td><td>As islands, via an integration</td><td class="yes">Native</td></tr>
              <tr><td>Interactivity with no JS</td><td class="yes">CSS signals</td><td>Hand-written CSS</td><td>Hand-written CSS</td></tr>
              <tr><td>Node required to build</td><td>Not for static sites</td><td>Yes</td><td>Yes</td></tr>
              <tr><td>Go components &amp; API routes</td><td class="yes">One binary</td><td class="no">No</td><td class="no">No</td></tr>
              <tr><td>SSR / ISR / streaming</td><td class="yes">Yes (Node sidecar)</td><td>SSR and streaming; ISR on some hosts</td><td class="yes">Yes</td></tr>
              <tr><td>MCP server</td><td>Compiler-aware: pages, hydration, bundles, undoable edits; most tools need no dev server</td><td>Docs search</td><td>Dev-server runtime tools and docs</td></tr>
            </tbody>
          </table>
        </div>
      </section>

      <section class="section">
        <h2 class="section-title">Built for speed</h2>
        <p class="section-lede">
          A cold build of the counter page in {buildTime(krateBuild.medianMs)} against {buildTime(nextBuild.medianMs)} for
          Next.js {nextBuild.version}{nextBuild.bundler ? ` (${nextBuild.bundler})` : ""}, {kb(krateBuild.pageJsGzipBytes!)} of JavaScript loaded by the page against {kb(nextBuild.pageJsGzipBytes!)},
          and Go API routes compiled into a native sidecar. <a href="/docs/guides/benchmarks/">See the benchmarks</a>.
        </p>
        <BenchChart />
        <div class="stats">
          <div class="stat"><div class="stat-value">{buildTime(krateBuild.medianMs)}</div><div class="stat-label">Cold build, counter page</div></div>
          <div class="stat"><div class="stat-value">{thousands(goApi.rps)}</div><div class="stat-label">req/s, Go API route via krate serve</div></div>
          <div class="stat"><div class="stat-value">{kb(krateBuild.pageJsGzipBytes!)}</div><div class="stat-label">JS loaded by the counter page, gzipped</div></div>
          <div class="stat"><div class="stat-value">0 kB</div><div class="stat-label">JS on static pages</div></div>
        </div>
      </section>

      <section class="cta-band cta-dual">
        <div class="cta-copy">
          <h2>Build something great.</h2>
          <p>Start a new app, or see what it takes to move an existing Next.js one.</p>
          <a class="btn btn-primary" href="/docs/getting-started/">Get started</a>
        </div>
        <div class="cta-cards">
          <div class="cta-card">
            <h3>New app</h3>
            <Code lang="bash" showCopy>{`npx create-krate-app@latest my-app
cd my-app
npm run dev`}</Code>
            <p>React by default. Add <code>--template krate</code> for the signals starter.</p>
          </div>
          <div class="cta-card">
            <h3>Existing Next.js app</h3>
            <Code lang="bash" showCopy>{`npx -p @krate/core krate migrate nextjs .`}</Code>
            <p>A dry run: it writes nothing until you add <code>--apply</code>. It starts with a preflight summary, for example:</p>
            <pre class="cta-output" tabindex={0}><code>{`Preflight:
  routes: 12 total, 11 auto (92%), 1 manual
  files: 34 planned (33 create, 1 overwrite)
  manual: 2 item(s) (1 blocker, 1 advisory)
  blockers:
    1. getStaticProps - 1 file, 1 route (pages/posts.tsx)
  advisory:
    1. install updated dependencies - 1 file (package.json)`}</code></pre>
            <p><a href="/docs/guides/migrating-from-nextjs/">Read the migration guide</a>.</p>
          </div>
        </div>
      </section>
    </>
  );
}
