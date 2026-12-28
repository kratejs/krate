import { createSignal, createEffect } from '@krate/runtime';
import { main, onViewMessage, pane, split } from '@krate/app/window';

// The main page splits three more views off its window: a toolbar on top, a
// sidebar on the left and a log under the main page. Drag the dividers; the
// panes keep their minimum sizes, and the toolbar keeps its 40 pixels. Each
// view is a route of this same app and shares its web process.
export default function Home() {
  const [status, setStatus] = createSignal('opening views...');
  const [heard, setHeard] = createSignal('');
  // The views that loaded, with the latest size their page reported.
  const [loaded, setLoaded] = createSignal<[string, string][]>([]);

  createEffect(() => {
    openViews().catch((e) => setStatus('could not open the views: ' + (e instanceof Error ? e.message : String(e))));
  });

  async function openViews() {
    const win = main();
    // A narrower scope for the log: it may use nothing but the window API.
    const sidebar = await win.addView({ id: 'sidebar', path: '/sidebar', side: 'left', size: 0.25, minWidth: 180 });
    const log = await win.addView({
      id: 'log', path: '/log', side: 'bottom', size: 0.3, minHeight: 90, permissions: ['window'],
    });
    const toolbar = await win.addView({ id: 'toolbar', path: '/toolbar', side: 'top' });
    setStatus('views: ' + (await win.views()).map((v) => v.id).join(', '));
    await log.post({ line: 'sidebar and log are open' });
    // Name the whole layout: the toolbar on top with a fixed height (no divider),
    // the sidebar left, this page above the log. After the user drags a divider,
    // win.layout() returns the ratios to save and set back.
    await win.setLayout(
      split(
        'vertical',
        pane(toolbar, { height: 40 }),
        split(
          'horizontal',
          pane(sidebar, { minWidth: 180 }),
          split('vertical', pane(win.id, { minWidth: 240, minHeight: 120 }), pane(log, { minHeight: 90 }), 0.7),
          0.25,
        ),
      ),
    );
  }

  onViewMessage(({ from, data }) => {
    const size = (data as { loaded?: string }).loaded;
    if (size) {
      const cur = loaded();
      const i = cur.findIndex(([id]) => id === from);
      setLoaded(i === -1 ? [...cur, [from, size]] : cur.map((e, j): [string, string] => (j === i ? [from, size] : e)));
    } else setHeard(from + ': ' + JSON.stringify(data));
  });

  return (
    <main>
      <h1>Native Views</h1>
      <p id="status">{status()}</p>
      <p id="loaded">{loaded().map(([id, s]) => id + ' ' + s).join(', ')}</p>
      <p id="heard">{heard()}</p>
    </main>
  );
}
