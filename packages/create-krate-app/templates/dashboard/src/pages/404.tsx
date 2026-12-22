export default function NotFound() {
  return (
    <main className="message">
      <Head>
        <title>Page not found</title>
      </Head>
      <p className="message-code">404</p>
      <h1>Page not found</h1>
      <p className="muted">The address may be mistyped, or the page has moved.</p>
      <Link className="button-link" href="/dashboard">Go to the dashboard</Link>
    </main>
  );
}
