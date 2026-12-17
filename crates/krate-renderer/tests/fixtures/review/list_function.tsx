import { useState, useEffect, useRef } from 'react';
function Row({item}) {
  const [n,set] = useState(0);
  const input = useRef(null);
  useEffect(() => () => { document.title += 'cleanup'; }, []);
  return <button id={item.id} ref={input} onClick={() => set(n+1)}>{item.id}{n}</button>;
}
export default function Page() {
  const [rows,set] = useState([{id:'a'},{id:'b'}]);
  return <div><button id="swap" onClick={() => set(rows.slice().reverse().map(x => ({...x})))}>swap</button>
    {rows.map(function(item) { return <Row key={item.id} item={item} />; })}</div>;
}
