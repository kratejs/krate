import { Badge } from "../components/Badge";
import * as Icons from "../icons";

export default function Page() {
  const n = 3;
  return (
    <main>
      <section class="hero">
        <h1>Title</h1>
        <Badge label="x" />
        <Icons.Star />
      </section>
      <aside>{n}</aside>
    </main>
  );
}
