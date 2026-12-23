import { createSignal, createMemo, createEffect } from '@krate/runtime';

export default function Counter() {
  const [n, setN] = createSignal(0);
  const [log, setLog] = createSignal('');
  const double = createMemo(() => n() * 2);
  createEffect(() => {
    setLog('effect saw ' + n());
  });
  return (
    <main>
      <h1>Counter</h1>
      <p id="n">Count: {n()}</p>
      <p id="double">Double: {double()}</p>
      <p id="log">{log()}</p>
      <button id="inc" class={n() > 2 ? 'big' : 'small'} disabled={n() >= 5} onClick={() => setN(n() + 1)}>
        +
      </button>
      <button id="dec" aria-pressed={n() < 0} data-n={n()} onClick={() => setN(n() - 1)}>
        -
      </button>
      {n() > 1 ? <b id="many">many: {n()}</b> : <i id="few">few</i>}
      {n() < 0 && <em id="neg">negative</em>}
      <a href="/list" id="to-list">list</a>
    </main>
  );
}
