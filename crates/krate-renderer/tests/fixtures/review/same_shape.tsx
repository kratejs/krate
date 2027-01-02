import { useState } from "react";

function Card({ kind }) {
  if (kind === 2) return <section><div className="c"><h2>Third</h2><p>of <b>three</b></p><i>c</i></div><u>{kind}</u></section>;
  return kind
    ? <section><div className="b"><h2>Second</h2><p>of <b>two</b></p><i>b</i></div><u>{kind}</u></section>
    : <section><div className="a"><h2>First</h2><p>of <b>one</b></p><i>a</i></div><u>{kind}</u></section>;
}
const html = ["<b>one</b>", "<i>two</i>", "three"];
export default function Page() {
  const [n, set] = useState(0);
  return <main>
    <Card kind={n} />
    {n === 1 ? <div id="h" dangerouslySetInnerHTML={{ __html: "<b>x</b>" }} /> : <div id="h" dangerouslySetInnerHTML={{ __html: "<i>y</i>" }} />}
    <div id="live" dangerouslySetInnerHTML={{ __html: html[n] }} />
    {n ? <p><svg viewBox="0 0 4 4"><g><path d="M0 0h4" /></g><circle r="2" /></svg>{n}</p> : <p><svg viewBox="0 0 4 4"><g><path d="M4 4v4" /></g><circle r="1" /></svg>{n}</p>}
    <button id="next" onClick={() => set((n + 1) % 3)}>next</button>
  </main>;
}
