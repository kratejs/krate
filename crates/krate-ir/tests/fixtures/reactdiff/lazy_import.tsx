import { lazy, Suspense } from "react";

// The module cannot load during a static render.
const Remote = lazy(() => import("./remote-panel"));

export default function Fixture() {
  return (
    <div>
      <Suspense fallback={<span className="spinner">Loading panel...</span>}>
        <Remote />
      </Suspense>
    </div>
  );
}
