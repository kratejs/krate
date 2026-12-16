import { lazy, Suspense } from "react";

function Panel() {
  return <section>panel</section>;
}

function Sidebar() {
  return <aside>sidebar</aside>;
}

// Promises settle after a static render: these suspend.
const Later = lazy(() => Promise.resolve({ default: Panel }));
const Gated = lazy(() => new Promise<{ default: typeof Sidebar }>(() => {}));

export default function Fixture() {
  return (
    <div>
      <h1>Dashboard</h1>
      <Suspense fallback={<p id="outer">Loading page...</p>}>
        <p>content before</p>
        <Later />
      </Suspense>
      <Suspense fallback={<p id="outer2">Loading layout...</p>}>
        <p>shown</p>
        <Suspense fallback={<p id="inner">Loading sidebar...</p>}>
          <Gated />
        </Suspense>
      </Suspense>
      <footer>static footer</footer>
    </div>
  );
}
