import { LinkButton } from "@krate/components";

export default function NotFound() {
  return (
    <main className="message">
      <Head>
        <title>Page not found</title>
      </Head>
      <p className="message-code">404</p>
      <h1>Page not found</h1>
      <p className="muted">The address may be mistyped, or the page has moved.</p>
      <LinkButton href="/dashboard">Go to the dashboard</LinkButton>
    </main>
  );
}
