import { Card } from "@acme/ui";

function pick<T,>(xs: T[]): T {
  return xs[0];
}

export const Panel = ({ rows }: { rows: string[] }) => (
  <Card tone="plain">
    <Card.Footer />
    <Card.Body>
      {/* first row */}
      <p>{pick(rows)}</p>
    </Card.Body>
  </Card>
);
