import { useState } from 'react';
// A value that shows a text, then an element, nothing, a list and a text again,
// between texts that do not change.
const shown = [
  'one',
  '',
  2,
  <b id="b" onClick={() => window.__log.push('b')}>three</b>,
  null,
  [<i key="x">x</i>, 'y'],
  0,
  <><u>four</u>five</>,
  false,
  'six',
];
function Twice({ children }) {
  return <p id="twice">{children}-{children}</p>;
}
function Text({ n }) {
  return <>{`text ${n}`}</>;
}
export default function Page() {
  const [n, set] = useState(0);
  const v = shown[n % shown.length];
  return <div>
    <button id="next" onClick={() => set(n + 1)}>next</button>
    <p id="mid">before {v} after</p>
    <p id="only">{v}</p>
    <p id="pair">{n}{v}{n}</p>
    <p id="or">{n % 2 ? 'odd' : 'even'} {n % 3 === 0 && 'third'} {n % 4 === 0 ? <em>fourth</em> : 'no'}</p>
    <Twice>{v}</Twice>
    <Text n={n} />
  </div>;
}
