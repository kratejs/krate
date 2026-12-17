import { useState } from "react";
export default function Page() {
  const [n, set] = useState(1);
  return <div><button id="go" onClick={() => set(n + 1)}>{n}</button>
    {[1, 2].map(x => <p title={String(n)}>{x * n}</p>)}</div>;
}
