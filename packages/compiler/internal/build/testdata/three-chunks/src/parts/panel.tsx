import { createSignal } from "@krate/runtime";

// The scene's module is fetched when the visitor asks for it.
export function Panel() {
  const [color, setColor] = createSignal("red");
  let slot: HTMLDivElement | undefined;
  return (
    <section>
      <button id="go" onClick={() => setColor("blue")}>{color()}</button>
      <button id="load" onClick={() => import("./entry").then((m) => m.show(slot!, () => color()))}>load</button>
      <div id="slot" ref={slot}></div>
    </section>
  );
}
