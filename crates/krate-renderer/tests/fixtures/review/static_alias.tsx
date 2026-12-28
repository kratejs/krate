import { useState } from "react";
export default function Page() {
  const [n, set] = useState(1);
  let rows = [1];
  if (n > 1) rows = [n, n + 1];
  return <div><button id="go" onClick={() => set(n + 1)}>{n}</button>
    {rows.map(x => <p>{x}</p>)}</div>;
}
