// Mounts the page, then loads the client router when the visitor first
// interacts or the browser is idle after load, so it is not on the page's
// critical path. A link followed before it arrives navigates normally.
const script = document.querySelector('body > script[type=module][data-krate-page]');
const mounted = import(script.dataset.kratePage).then((entry) => entry.mount());
const events = ['pointerdown', 'mouseover', 'touchstart', 'keydown', 'focusin'];
let started = false;
function load(trigger) {
  if (started) return;
  started = true;
  for (const type of events) removeEventListener(type, load, true);
  Promise.all([mounted, import('krate:router')]).then(([dispose, router]) => router.start(dispose, trigger));
}
for (const type of events) addEventListener(type, load, { capture: true, passive: true });
const idle = () => (self.requestIdleCallback ? requestIdleCallback(() => load(), { timeout: 2000 }) : setTimeout(load, 200));
if (document.readyState === 'complete') idle();
else addEventListener('load', idle, { once: true });
