import { Studio } from "../home/studio";
import { HeroTabs, Pipeline, BenchChart } from "../home/sections";
import { DemoTeasers } from "../home/panes";
import "../styles/demos.css";
import "../styles/home.css";
import "../styles/store.css";
import benchmarks from "../data/benchmarks.json";

const krate = benchmarks.build.find((r) => r.id === "krate")!;
const next = benchmarks.build.find((r) => r.id === "nextjs")!;
const saving = Math.round(100 * (1 - krate.pageJsGzipBytes! / next.pageJsGzipBytes!));
const charts = [
  {
    title: "JavaScript downloaded",
    values: [krate.pageJsGzipBytes!, next.pageJsGzipBytes!],
    divisor: 1024,
    digits: 1,
    unit: "KB",
  },
  { title: "Time to build", values: [krate.medianMs, next.medianMs], divisor: 1000, digits: 2, unit: "s" },
];

export default function Home() {
  return (
    <>
      <Head>
        <title>Krate - React for web and desktop</title>
        <meta
          name="description"
          content="Build websites and desktop apps with familiar React components. Krate turns pages into HTML and adds JavaScript where people interact."
        />
      </Head>
      <div class="store">
        <h1>
          Write React.
          <br />
          Ship lighter pages<span>.</span>
        </h1>
        <p>
          Build websites and desktop apps with familiar React components. Krate turns pages into HTML and adds
          JavaScript where people interact.
        </p>
        <div class="actions">
          <a class="btn btn-primary" href="/docs/getting-started/">
            Get started →
          </a>
          <a class="btn btn-secondary" href="/playground/">
            Try the playground
          </a>
        </div>
        <Studio />
        <section class="proof">
          <h2>How much lighter than Next.js?</h2>
          <p>
            We built the same interactive counter and 100-item list with Krate and Next.js. The Krate page
            loaded {saving}% less JavaScript.
          </p>
          <div class="charts">
            {charts.map((chart) => (
              <div>
                <h3>{chart.title}</h3>
                {chart.values.map((value, i) => (
                  <div class="bar">
                    <span>{i === 0 ? "Krate" : "Next.js"}</span>
                    <i style={"width:" + (100 * value) / Math.max(...chart.values) + "%"} />
                    <b>
                      {(value / chart.divisor).toFixed(chart.digits)} {chart.unit}
                    </b>
                  </div>
                ))}
              </div>
            ))}
          </div>
          <p class="fine">
            Compressed page JavaScript and median of {benchmarks.buildMeta.runs} cold builds on{" "}
            {benchmarks.meta.os.split(" ")[0].replace("_NT", "")}. Next.js {next.version} used {next.bundler}.
            Your results will depend on your project.{" "}
            <a class="link" href="/docs/guides/benchmarks/">
              Full benchmarks →
            </a>
          </p>
        </section>
        <section class="move">
          <div>
            <h2>Already using Next.js?</h2>
            <p>
              Preview which pages Krate can move and where you’ll need to make changes. The preview leaves
              your files untouched.
            </p>
          </div>
          <a class="btn btn-secondary" href="/docs/guides/migrating-from-nextjs/">
            Migration guide →
          </a>
        </section>
      </div>
      <details class="examples">
        <summary>Explore the compiler, live demos and benchmark results</summary>
        <h2>Try a component</h2>
        <HeroTabs />
        <h2>Follow a counter from TSX to HTML</h2>
        <Pipeline />
        <h2>Compare build times, page size and API performance</h2>
        <BenchChart />
        <h2>More live examples</h2>
        <DemoTeasers />
        <a href="/demos/">Browse all demos →</a>
      </details>
    </>
  );
}
