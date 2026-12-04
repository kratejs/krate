import { getView } from '@krate/app/window';

// Tells the main page the size of this view's page, now and whenever the
// layout resizes it. A resize that lands before the page's first layout fires
// no "resize" event in WebKitGTK, so this observes a box that fills the page.
export function reportSize() {
  const box = document.createElement('div');
  box.style.cssText = 'position:fixed;inset:0;visibility:hidden;pointer-events:none';
  document.body.append(box);
  new ResizeObserver(() => void getView('main').post({ loaded: innerWidth + 'x' + innerHeight })).observe(box);
}
