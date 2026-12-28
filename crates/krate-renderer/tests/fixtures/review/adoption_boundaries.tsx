import { useState } from "react";

const notice = <small>module notice</small>;

export default function Page() {
  const [on, setOn] = useState(false);
  const [rows, setRows] = useState([["a", "b"], [], ["c"]]);
  return <main>
    <button id="toggle" onClick={() => {
      setOn(!on);
      setRows(rows.slice().reverse());
    }}>toggle</button>
    {notice}
    <p>left {on ? "x" : ""}{on ? "" : "y"} right</p>
    <pre>{"\n"} {on ? "a" : "b"}{"  "}</pre>
    <input data-preserve="" defaultValue="server" />
    <textarea data-preserve="" defaultValue="server" />
    <select data-preserve="" defaultValue="a"><option value="a">A</option><option value="b">B</option></select>
    <section>{rows.map((row, i) => <div key={i}>
      {row.map(value => <span>{value}</span>)}
    </div>)}</section>
    <aside dangerouslySetInnerHTML={{__html: on ? "<b>new</b>" : "<i>old</i>"}} />
    <svg><title>Diagram</title><g><text>{on ? "new" : "old"}</text></g></svg>
    <math><mi>{on ? "x" : "y"}</mi></math>
  </main>;
}
