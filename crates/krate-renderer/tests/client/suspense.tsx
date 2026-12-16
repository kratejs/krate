import { Suspense, lazy, use } from "react";

const Panel = lazy(() => import("./panel"));
const data = Promise.resolve(["a", "b"]);

function Items() {
  const items = use(data);
  return <ul>{items.map((i) => <li key={i}>{i}</li>)}</ul>;
}

export default function Page() {
  return (
    <Suspense fallback={<p>loading</p>}>
      <Items />
      <Panel />
    </Suspense>
  );
}
