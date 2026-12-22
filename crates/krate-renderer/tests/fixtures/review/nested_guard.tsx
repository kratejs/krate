import { useState } from "react";

function Panel({ result = null, visible }) {
  const open = result !== null && visible;
  return <section>{open && result ? <div>
    {result.image ? <b>{result.image}</b> : null}
    <p title={result.label} className={result.image ? "photo" : "text"}>{result.label}</p>
  </div> : null}</section>;
}
export default function Page() {
  const [item, set] = useState(null);
  const [tick, bump] = useState(0);
  function summary() {
    if (!item) return null;
    return <p>{item.icon && <i>{item.icon}</i>}{item.label}</p>;
  }
  return <main>
    <button id="toggle" onClick={() => set(item ? null : { label: "ready", image: "icon" })}>Toggle</button>
    <button id="tick" onClick={() => bump(tick + 1)}>Tick</button>
    {summary()}
    <Panel result={item} visible={tick >= 0} />
  </main>;
}
