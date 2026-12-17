import { useState } from "react";
import { rows } from "./mutable_rows";
export default function Page() {
  const [n, set] = useState(1);
  return <div><button id="go" onClick={() => { rows.push(n + 1); set(n + 1); }}>{n}</button>
    {rows.map(x => <p>{x}</p>)}</div>;
}
