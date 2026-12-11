// Snap to the sections with the layout's instance.
import { createEffect, onCleanup } from '@krate/runtime';
import { createLenis } from '@krate/scroll';
import Snap from '@krate/scroll/snap';
import Sections from '../../components/sections';

export default function SnapPage() {
  const lenis = createLenis();
  createEffect(() => {
    const l = lenis();
    if (!l) return;
    const snap = new Snap(l, { type: 'mandatory', debounce: 150, duration: 0.4 });
    snap.addElements(document.querySelectorAll<HTMLElement>('.snap'));
    onCleanup(() => snap.destroy());
  });
  return (
    <main>
      <h1 id="title">snap</h1>
      <Sections prefix="snap" />
    </main>
  );
}
