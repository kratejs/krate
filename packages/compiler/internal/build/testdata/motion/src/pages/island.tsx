// The showcase on a server-rendered page: the "use client" module runs as a
// Preact island, where @krate/motion resolves to its island build.
import Showcase from "../components/showcase";

export default async function Page() {
  const title = await Promise.resolve("motion island");
  return (
    <main>
      <h1>{title}</h1>
      <Showcase />
    </main>
  );
}
