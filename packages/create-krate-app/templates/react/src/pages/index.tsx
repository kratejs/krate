import Counter from "@/components/Counter";

export default function Home() {
  return (
    <>
      <Head>
        <title>__PROJECT_DISPLAY_NAME__</title>
        <meta
          name="description"
          content="A Krate app - signal-based reactivity, compiled to static HTML."
        />
      </Head>

      <section className="hero">
        <div className="hero-badge">Signals - SSG - Go-native</div>
        <h1 className="hero-title">You just built a Krate app.</h1>
        <p className="hero-subtitle">
          This page was server-rendered to static HTML at build time. The
          counter below is hydrated with a tiny signal-based runtime - no React,
          no bundler subprocess.
        </p>
        <div className="hero-actions">
          <Link className="btn btn-primary" href="/about">Learn more</Link>
          <a
            className="btn btn-secondary"
            href="https://krate.js.org/docs/getting-started/"
          >
            Read the docs
          </a>
        </div>
      </section>

      <section className="demo">
        <div className="demo-card">
          <h2>Try the counter</h2>
          <Counter />
        </div>
      </section>
    </>
  );
}
