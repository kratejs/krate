import { createEffect } from '@krate/runtime';
import { reportSize } from '../lib/report-size';

// A custom title bar: a view of its own with a fixed height (see the layout in
// index.tsx), so the window can resize without the page re-setting a ratio.
export default function Toolbar() {
  createEffect(reportSize);
  return (
    <main>
      <strong>Native Views</strong>
    </main>
  );
}
