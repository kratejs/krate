export default function NotFound() {
  return (
    <div className="not-found">
      <Head>
        <title>404 - Page not found</title>
      </Head>
      <div className="not-found-code">404</div>
      <h1>Page not found</h1>
      <p>That page doesn't exist. Head back home and try again.</p>
      <Link className="btn btn-primary" href="/">Go home</Link>
    </div>
  );
}
