import { useState } from "react";

function Mark({ kind }) {
  if (kind === 0) {
    return <svg><path d="M0 0" /></svg>;
  } else if (kind === 1) {
    return <b>one</b>;
  } else if (kind === 2) {
    return null;
  }
  return <svg><circle r="1" /></svg>;
}
export default function Page() {
  const [n, set] = useState(3);
  return <main>
    {[0, 1, 2, 3].map((kind) => <p key={kind}><Mark kind={kind} /> text {kind}</p>)}
    <div>before <Mark kind={n} /> after {n}</div>
    <button id="next" onClick={() => set((n + 1) % 4)}>next</button>
  </main>;
}
