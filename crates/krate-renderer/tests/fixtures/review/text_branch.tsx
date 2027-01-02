import { useState } from "react";

// `on` is markup here, and a condition between texts there.
function Mark({ on }) {
  return <i>{on}</i>;
}
export default function Page() {
  const [n, set] = useState(3);
  const [on, toggle] = useState(false);
  return <main>
    <p>{n} {on ? "on" : "off"} {n * 2} {String(on)}</p>
    <Mark on={<b>{n}</b>} />
    <button id="add" onClick={() => set(n + 1)}>add</button>
    <button id="toggle" onClick={() => toggle(!on)}>toggle</button>
  </main>;
}
