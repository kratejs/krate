import { Card } from "@acme/ui";

function pick<T,>(xs: T[]): T {
  return xs[0];
}

export const Panel = ({ rows }: { rows: string[] }) => (
  <Card tone="plain">
    <Card.Body>
      {/* first row */}
      <p>{pick(rows)}</p>
    </Card.Body>
    <Card.Footer>
      <div>
        <b>x</b>
      </div>
    </Card.Footer>
  </Card>
);
