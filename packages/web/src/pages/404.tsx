export default function NotFound() {
  return (
    <div class="not-found">
      <Head>
        <title>404 - Page not found - Krate</title>
        <meta name="description" content="The page you requested could not be found. Browse the Krate documentation home instead." />
        <meta name="robots" content="noindex" />
      </Head>
      <div class="not-found-code">404</div>
      <h1>Page not found</h1>
      <p>The link may have changed. Start again from the homepage or search the docs.</p>
      <div class="hero-actions">
        <a class="btn btn-primary" href="/">Back home →</a>
        <a class="btn btn-secondary" href="/docs/">Read the docs</a>
      </div>
    </div>
  );
}
