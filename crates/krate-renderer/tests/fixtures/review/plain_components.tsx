import { memo, useState } from 'react';
// Components with neither markup nor hooks, and functions that only look like one.
function Text({ n }) {
  return `text ${n}`;
}
const Count = (props) => props.n * 2;
const Maybe = ({ n }) => (n % 2 ? 'odd' : null);
function Gate({ open, children }) {
  if (!open) return null;
  return children;
}
const Kept = memo(({ n }) => `kept ${n}`);
const KeptFn = memo(function KeptFn({ n }) {
  return n > 1 ? `more ${n}` : 'few';
});
function Upper(s) {
  return s.toUpperCase();
}
function Inner() {
  const [k, set] = useState(0);
  return <button id="inner" onClick={() => set(k + 1)}>inner {k}</button>;
}
export default function Page() {
  const [n, set] = useState(0);
  return <div>
    <button id="next" onClick={() => set(n + 1)}>next</button>
    <p><Text n={n} /></p>
    <p>a <Text n={n} /> b <Count n={n} /> c</p>
    <p><Maybe n={n} /></p>
    <p><Gate open={n % 3 !== 1}><b>shown {n}</b></Gate></p>
    <p><Gate open><Inner /></Gate></p>
    <p><Kept n={n} /> <KeptFn n={n} /></p>
    <p>{Upper('call ' + n)}</p>
    <ul>{[1, 2].map((i) => <li key={i}><Text n={n + i} /></li>)}</ul>
  </div>;
}
