// Mounts the page, then loads the client router when the visitor first
// interacts or the browser is idle after load, so it is not on the page's
// critical path. A link followed before it arrives navigates normally.
const script = document.querySelector('body > script[type=module][data-krate-page]');
const mounted = import(script.dataset.kratePage).then((entry) => entry.mount());
// The page's other modules, so that they load at once and not one import
// level at a time. In the head these links would compete with the stylesheets
// and hold up the first paint. The timer is for a hidden page, which has no
// frames.
const rest = document.querySelector('body > template[data-krate-preload]');
if (rest) {
  const add = () => document.head.append(rest.content);
  requestAnimationFrame(() => setTimeout(add));
  setTimeout(add, 300);
}
const events = ['pointerdown', 'mouseover', 'touchstart', 'keydown', 'focusin'];
let started = false;
function load(trigger) {
  if (started) return;
  started = true;
  for (const type of events) removeEventListener(type, load, true);
  Promise.all([mounted, import('krate:router')]).then(([dispose, router]) => resolveRouter(router.start(dispose, trigger)));
}
// Until the router is there, a navigation through the runtime's router API
// (useRouter().refresh() after an action) loads it and waits for it.
let resolveRouter;
const ready = new Promise((r) => (resolveRouter = r));
const later = (name) => (...args) => {
  load();
  return ready.then((r) => r[name](...args));
};
const LIVE = Symbol.for('krate.router');
const base = script.dataset.kratePage.slice(0, script.dataset.kratePage.indexOf('/assets/'));
globalThis[LIVE] ||= {
  push: later('push'),
  replace: later('replace'),
  refresh: later('refresh'),
  prefetch: later('prefetch'),
  back: () => history.back(),
  forward: () => history.forward(),
  invalidate: () => {},
  subscribe(fn) {
    let off = null;
    let stopped = false;
    ready.then((r) => {
      if (!stopped) off = r.subscribe(fn);
    });
    return () => {
      stopped = true;
      off?.();
    };
  },
  getState() {
    const u = new URL(location.href);
    let pathname = u.pathname;
    if (base && (pathname === base || pathname.startsWith(base + '/'))) pathname = pathname.slice(base.length) || '/';
    return { url: u.href, pathname, search: u.search, hash: u.hash, status: 'idle' };
  },
};
// An action that revalidated server data refreshes the page (the runtime
// leaves it to the router registered here).
addEventListener('krate:revalidate', () => void globalThis[LIVE].refresh());
for (const type of events) addEventListener(type, load, { capture: true, passive: true });
const idle = () => (self.requestIdleCallback ? requestIdleCallback(() => load(), { timeout: 2000 }) : setTimeout(load, 200));
if (document.readyState === 'complete') idle();
else addEventListener('load', idle, { once: true });
