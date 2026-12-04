import { createEffect, createSignal } from '@krate/runtime';
import { onViewMessage } from '@krate/app/window';
import { reportSize } from '../lib/report-size';

export default function Log() {
  const [lines, setLines] = createSignal<string[]>([]);
  onViewMessage(({ from, data }) => {
    const line = (data as { line?: string }).line ?? JSON.stringify(data);
    setLines([...lines(), (from || 'host') + ': ' + line]);
  });
  // Tell the main page this view loaded, and at what size; again whenever the
  // layout resizes it.
  createEffect(reportSize);
  return (
    <main>
      <h2>Log</h2>
      <pre id="lines">{lines().join('\n')}</pre>
    </main>
  );
}
