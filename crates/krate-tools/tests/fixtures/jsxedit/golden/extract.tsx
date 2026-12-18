==> src/pages/extract.tsx
import { Badge } from "../components/Badge";
import * as Icons from "../icons";
import { Hero } from "../components/Hero";

export default function Page() {
  const n = 3;
  return (
    <main>
      <Hero />
      <aside>{n}</aside>
    </main>
  );
}
==> src/components/Hero.tsx
import { Badge } from "./Badge";
import * as Icons from "../icons";

export function Hero() {
  return (
    <section class="hero">
      <h1>Title</h1>
      <Badge label="x" />
      <Icons.Star />
    </section>
  );
}
