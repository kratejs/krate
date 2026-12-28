import { createSignal } from '@krate/runtime';
export function Tally() {
  const [n, setN] = createSignal(0);
  return <button id="tally" onClick={() => setN(n() + 1)}>tally {n()}</button>;
}
