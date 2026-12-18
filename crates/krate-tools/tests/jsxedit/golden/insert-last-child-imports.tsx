import { Badge, BadgeGroup } from "../components/Badge";
import { Chip } from "../components/Chip";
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
      <footer style={{ color: "red", marginTop: 4 }}>
        <span className={`x ${tone} y`}>{label}</span>
        <Badge label="b" />
        <Chip />
      </footer>
    </article>
  );
}
