// The Krate SPA router scrolls the page on soft navigations (to the top, to a
// hash, back to a saved position). A window instance registers itself as
// `globalThis.__krate_scroller` so those scrolls go through it and its
// animation state stays in step; without one the router scrolls natively.
// The global keeps the contract free of module identity: the page runtime,
// a Krate page and a Preact island may each bundle their own copy.

import type { Lenis } from './lenis.js';

/** What the router calls (see packages/runtime/src/router.ts). */
export interface PageScroller {
  /** Scroll to `target`: 'restore' (back/forward), 'top' (a new page) or 'hash'. */
  scrollTo(target: number | Element, reason: 'restore' | 'top' | 'hash'): void;
  /** The new page has rendered: measure again. */
  resize(): void;
}

const KEY = '__krate_scroller';

interface Registered extends PageScroller {
  lenis: Lenis;
}

function scrollerFor(lenis: Lenis): Registered {
  return {
    lenis,
    scrollTo(target, reason) {
      const anchors = lenis.options.anchors;
      const smooth = reason === 'hash' && !!anchors;
      lenis.scrollTo(target, {
        ...(smooth && typeof anchors === 'object' ? anchors : {}),
        immediate: !smooth,
        force: true,
      });
    },
    resize: () => lenis.resize(),
  };
}

export function registerPageScroller(lenis: Lenis): void {
  (globalThis as Record<string, unknown>)[KEY] = scrollerFor(lenis);
}

export function unregisterPageScroller(lenis: Lenis): void {
  const g = globalThis as Record<string, unknown>;
  const cur = g[KEY] as Registered | undefined;
  if (cur && cur.lenis === lenis) delete g[KEY];
}

/** The registered page scroller, if a window instance is mounted. */
export function pageScroller(): PageScroller | undefined {
  return (globalThis as Record<string, unknown>)[KEY] as PageScroller | undefined;
}
