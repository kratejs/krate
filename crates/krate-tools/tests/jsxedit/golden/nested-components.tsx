import { Card } from "@acme/ui";

function pick<T,>(xs: T[]): T {
  return xs[0];
}

export const Panel = ({ rows }: { rows: string[] }) => (
  <Card tone="plain">
    <Card.Body padded={true}>
      <Card.Title>T</Card.Title>
      {/* first row */}
      <p>{pick(rows)}</p>
    </Card.Body>
    <Card.Footer />
  </Card>
);
