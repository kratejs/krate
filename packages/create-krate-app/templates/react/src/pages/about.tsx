export default function About() {
  return (
    <section className="hero">
      <Head>
        <title>About - __PROJECT_DISPLAY_NAME__</title>
      </Head>
      <h1 className="hero-title">About</h1>
      <p className="hero-subtitle">
        This is a static page, defined as{" "}
        <code>src/pages/about.tsx</code> and reachable at{" "}
        <code>/about</code>. Krate maps files under <code>src/pages/</code> to
        URLs automatically.
      </p>
      <div className="hero-actions">
        <Link className="btn btn-primary" href="/">Back home</Link>
      </div>
    </section>
  );
}
