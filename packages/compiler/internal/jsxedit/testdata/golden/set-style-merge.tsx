import { Badge } from "../components/Badge";
import type { ReactNode } from "react";

interface Props<T> {
  items: T[];
  tone?: "info" | "warn";
}

export function Card<T extends { id: string }>({ items, tone }: Props<T>) {
  const label = items.length as number;
  return (
    <article class="card shadow" data-tone={tone}>
      {/* the heading */}
      <h2 class="title">Hello &amp; welcome</h2>
      <img src="/a.png" />
      <p
        class="lead"
        id="intro"
      >
        Some text
      </p>
      <ul>
        {items.map((it) => <li key={it.id}>{it.id}</li>)}
      </ul>
      <Badge label="new" />
      <footer style={{ color: "blue", marginTop: 4, paddingTop: "8px" }}>
        <span className={`x ${tone} y`}>{label}</span>
      </footer>
    </article>
  );
}
