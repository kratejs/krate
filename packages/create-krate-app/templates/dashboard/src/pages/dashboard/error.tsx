import { Button } from "@krate/components";

// Shown when a page below /dashboard fails to render. The log has the details,
// under the same digest.
export default function DashboardError({ error, reset }: { error: { digest?: string }; reset: () => void }) {
  return (
    <div className="message" role="alert">
      <Head>
        <title>Something went wrong</title>
      </Head>
      <h1>Something went wrong</h1>
      <p className="muted">The page could not be loaded. Your data is safe.{error.digest ? ` Reference: ${error.digest}` : ""}</p>
      <Button onClick={reset}>Try again</Button>
    </div>
  );
}
