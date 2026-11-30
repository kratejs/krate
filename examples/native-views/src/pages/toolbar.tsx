import { createEffect } from '@krate/runtime';
import { getView } from '@krate/app/window';

// A custom title bar: a view of its own with a fixed height (see the layout in
// index.tsx), so the window can resize without the page re-setting a ratio.
export default function Toolbar() {
  createEffect(() => {
    const report = () => void getView('main').post({ loaded: innerWidth + 'x' + innerHeight });
    report();
    addEventListener('resize', report);
  });
  return (
    <main>
      <strong>Native Views</strong>
    </main>
  );
}
