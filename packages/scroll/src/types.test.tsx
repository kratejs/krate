// Type-checked only (tsc): lenis, lenis/react and lenis/snap code written
// against @krate/scroll in a Krate page.

import Lenis, { ReactLenis, SmoothScroll, createLenis, createScrollState, useLenis, type LenisOptions, type LenisRef, type ScrollToOptions } from './index.js';
import Snap, { type SnapOptions } from '@krate/scroll/snap';

const options: LenisOptions = { lerp: 0.1, duration: 1.2, orientation: 'vertical', gestureOrientation: 'both', anchors: { offset: -80 }, allowNestedScroll: 'smooth', autoRaf: true };
const scrollOptions: ScrollToOptions = { offset: 10, lock: true, immediate: false, force: true, programmatic: true, userData: { a: 1 }, onComplete: (l) => l.scroll };

export function vanilla(): void {
  const lenis = new Lenis(options);
  lenis.on('scroll', (l: Lenis) => l.progress);
  lenis.on('virtual-scroll', ({ deltaY, event }) => deltaY > 0 && event.type);
  lenis.scrollTo('#top', scrollOptions);
  lenis.scrollTo(document.body, { duration: 1, easing: (t) => t });
  const s: boolean | 'native' | 'smooth' = lenis.isScrolling;
  const n: number = lenis.velocity + lenis.lastVelocity + lenis.direction + lenis.limit + lenis.actualScroll + lenis.targetScroll + lenis.animatedScroll;
  const read: unknown[] = [s, n, lenis.rootElement, lenis.dimensions.limit.y, lenis.className, lenis.isHorizontal, lenis.isLocked, lenis.isStopped];
  console.log(read);
  const snapOptions: SnapOptions = { type: 'mandatory', distanceThreshold: '30%', debounce: 200, onSnapComplete: ({ index, value }) => (index ?? 0) + value };
  const snap = new Snap(lenis, snapOptions);
  snap.addElement(document.body, { align: ['start', 'end'] });
  snap.add(100)();
  lenis.destroy();
  Lenis.get(document.documentElement)?.raf(0);
}

export default function Page() {
  let ref: LenisRef | null = null;
  const lenis = useLenis((l) => l.scroll, [], 1);
  const get = createLenis();
  const state = createScrollState();
  return (
    <ReactLenis root options={options}>
      <SmoothScroll className="inner" ref={(r) => (ref = r)} style="height: 50vh">
        <button onClick={() => lenis.scrollTo(0)}>{state.progress()}</button>
        <button onClick={() => get()?.stop()}>{String(ref)}</button>
      </SmoothScroll>
    </ReactLenis>
  );
}
