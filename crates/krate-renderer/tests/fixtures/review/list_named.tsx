import { useState, useEffect, useRef } from 'react';
function Row({item}) {
  const [n,set] = useState(0);
  const input = useRef(null);
  useEffect(() => {
    const node = input.current;
    window.__log.push('mount ' + node.id);
    return () => { window.__log.push('cleanup ' + node.id); };
  }, []);
  return <button id={item.id} ref={input} onKeyDown={e => {
    if (e.key === 'r') document.getElementById('swap').click();
    if (e.key === 'v') window.__log.push(String(input.current === e.currentTarget && document.activeElement === input.current));
  }} onClick={() => set(n+1)}>{item.id}{n}</button>;
}
function renderRow(item) { return <Row key={item.id} item={item} />; }
export default function Page() {
  const [rows,set] = useState([{id:'a'},{id:'b'}]);
  return <div><button id="swap" onClick={() => set(rows.slice().reverse().map(x => ({...x})))}>swap</button>
    <button id="remove" onClick={() => set(rows.filter(x => x.id !== 'a'))}>remove</button>
    {rows.map(renderRow)}</div>;
}
