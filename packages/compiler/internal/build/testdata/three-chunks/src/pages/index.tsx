import { lazy } from "react";
import { createSignal, Suspense } from "@krate/runtime";

const Scene = lazy(() => import("../parts/scene").then((m) => ({ default: m.Scene })));

export default function Page() {
  const [color, setColor] = createSignal("red");
  return (
    <main>
      <button id="go" onClick={() => setColor("blue")}>{color()}</button>
      <Suspense fallback={<p id="fallback">loading</p>}>
        <Scene color={color()} />
      </Suspense>
    </main>
  );
}
