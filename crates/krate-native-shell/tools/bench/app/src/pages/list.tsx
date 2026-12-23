import { createSignal, onMount } from '@krate/runtime';

export default function List() {
  const [rows, setRows] = createSignal([]);
  onMount(() => {
    setRows(Array.from({ length: 10000 }, (_, i) => ({ id: i, name: 'Row ' + i, note: 'The note of row ' + i })));
  });
  return (
    <main style="font: 16px sans-serif">
      <ul id="rows" style="margin: 0; padding: 0; list-style: none">
        {rows().map((r) => (
          <li key={r.id} style="height: 32px; border-bottom: 1px solid #ccc; display: flex; gap: 16px; align-items: center">
            <b>{r.name}</b>
            <span>{r.note}</span>
          </li>
        ))}
      </ul>
    </main>
  );
}
