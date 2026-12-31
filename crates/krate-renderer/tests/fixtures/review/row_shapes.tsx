import { useEffect, useRef, useState } from 'react';
// Rows of one element, of several nodes, of a text, of nothing and of another
// element than before, as they move, go and come back.
const sets = [['a', 'b', 'c', 'd'], ['d', 'c', 'b', 'a'], ['b', 'e', 'd'], [], ['a', 'e'], ['e', 'a', 'b', 'c', 'd', 'f']];
function Row({ id, wide }) {
  const [n, set] = useState(0);
  const el = useRef(null);
  useEffect(() => {
    window.__log.push('mount ' + id + ' ' + (el.current && el.current.localName));
    return () => { window.__log.push('cleanup ' + id); };
  }, []);
  const props = { ref: el, className: 'r-' + id, onClick: () => set(n + 1) };
  return wide ? <h3 {...props}>{id}{n}</h3> : <h4 {...props}>{id}{n}</h4>;
}
export default function Page() {
  const [at, set] = useState(0);
  const [wide, setWide] = useState(false);
  const ids = sets[at % sets.length];
  return <div>
    <button id="next" onClick={() => set(at + 1)}>next</button>
    <button id="wide" onClick={() => setWide(!wide)}>wide</button>
    <ul>{ids.map((id, i) => <li key={id} className={i % 2 ? 'odd' : 'even'}>{i}{id}{at}</li>)}</ul>
    <section>{ids.map((id) => <Row key={id} id={id} wide={wide} />)}</section>
    <p>{ids.map((id) => id + at)}</p>
    <p>{ids.map((id) => (id === 'c' ? null : <b key={id}>{id}</b>))}</p>
    <p>{ids.map((id) => (wide ? <i key={id}>{id}</i> : <u key={id}>{id}</u>))}</p>
    <table><tbody>{ids.map((id) => <tr key={id}>{ids.map((x) => <td key={x}>{x === id ? at : x}</td>)}</tr>)}</tbody></table>
  </div>;
}
