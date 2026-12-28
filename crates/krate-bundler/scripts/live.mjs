// When a page counts as live, for the browser drivers of the tests. The HTML is
// there long before its code on a slow machine, and a click made meanwhile is
// lost, as a visitor's would be.

/** The longest wait for what has to happen: only a broken page takes it. */
export const LIMIT = 120000;

/** Sets the limits of a page's own waits. */
export function patient(page) {
  page.setDefaultTimeout(LIMIT);
  page.setDefaultNavigationTimeout(LIMIT);
  return page;
}

/** Waits until the page's module has mounted. */
export async function live(page) {
  await page.waitForLoadState('load');
  await page.evaluate(async () => {
    const boot = document.querySelector('body > script[type=module][data-krate-page]');
    const pause = () => new Promise((r) => setTimeout(r, 10));
    // Boot asks for the page's module first, so it mounts before this goes on.
    while (boot && !globalThis[Symbol.for('krate.router')]) await pause();
    const own = document.querySelector('body > script[type=module][src]');
    if (boot) await import(boot.dataset.kratePage);
    else if (own) await import(own.src);
    await pause();
  });
}

/** Waits until the page is live and its router has started. */
export async function routed(page) {
  await live(page);
  await page.waitForFunction(() => {
    if (!document.querySelector('body > script[type=module][data-krate-page]')) return true;
    // Until it is there, a stand-in without `mark` loads it on demand.
    return !!globalThis[Symbol.for('krate.router')]?.mark;
  }, null, { timeout: LIMIT });
}

/** Waits until the router has ended its navigation: the new page is live as soon
 * as its elements are there, but its scroll position and focus come after. */
export function arrived(page) {
  return page.waitForFunction(() => {
    const router = globalThis[Symbol.for('krate.router')];
    return !router || router.getState().status === 'idle';
  }, null, { timeout: LIMIT });
}

/** Waits until the island around a selector has mounted. */
export function mounted(page, selector) {
  return page.waitForFunction((s) => {
    const host = document.querySelector(s)?.closest('krate-island');
    return !!host?.__krateHandle;
  }, selector, { timeout: LIMIT });
}

/** Whether something comes true. */
export function comes(page, test, arg) {
  return page.waitForFunction(test, arg, { timeout: LIMIT }).then(() => true, () => false);
}

/** Waits until an element has this text, and returns the text it has. */
export async function text(page, selector, want) {
  await comes(page, ([s, t]) => document.querySelector(s)?.textContent === t, [selector, want]);
  return page.evaluate((s) => document.querySelector(s)?.textContent, selector);
}
