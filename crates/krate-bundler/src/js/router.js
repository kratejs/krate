import { restoreHosts } from 'krate:table-hosts';

// The entry module can be mounted repeatedly, including on history traversal.
const selector = 'body > script[type=module][data-krate-page]';
const root = document.getElementById('root');
const script = document.querySelector(selector);
let dispose;
let pending;
let current = new URL(location.href);
// Entries live under <base>/assets/; the first page's tells the base path.
const assets = script.dataset.kratePage.slice(0, script.dataset.kratePage.indexOf('/assets/') + 8);
const positions = new Map();
// How a change of only the query is shown: '' in place (the build rendered
// the page, whatever its query), else from a new document. The build marks
// pages rendered per request ('page') and those of a site whose middleware
// or rules may answer another URL differently ('url'). A page without a
// script cannot say, so it is asked for.
let varies = script.dataset.krateVaries ?? '';
let shown = script.dataset.kratePage;
let sequence = history.state?.krateEntry ?? 0;
let mounted = sequence;
// Documents fetched ahead of a navigation (hover, focus), by URL.
const prefetched = new Map();
const PREFETCH_DELAY = 65;
const LOADING_DELAY = 100;
// Head elements that belong to a page and follow it on navigation.
const PAGE_HEAD = 'meta[name]:not([name=viewport]):not([name=krate-build]), meta[property], link[rel=canonical], link[rel=alternate], link[rel=prev], link[rel=next], script[type="application/ld+json"], style:not([data-krate-boot])';

// Moves the focus to the target of a fragment. One that takes no focus gets a
// tabindex until the focus leaves it. The method comes from the prototype: a
// control named "focus" hides that of its form.
function focusTarget(target) {
  const focus = () => (target instanceof HTMLElement ? HTMLElement.prototype : target).focus?.call(target, { preventScroll: true });
  focus();
  if (document.activeElement === target || target.hasAttribute('tabindex')) return;
  target.setAttribute('tabindex', '-1');
  target.addEventListener('blur', () => target.removeAttribute('tabindex'), { once: true });
  focus();
}

function restore(url, key, refresh) {
  const pos = positions.get(key);
  if (pos) return scrollTo(...pos);
  if (url.hash) {
    let name = url.hash.slice(1);
    try { name = decodeURIComponent(name); } catch { /* use the literal fragment */ }
    const target = document.getElementById(name);
    if (target) {
      target.scrollIntoView();
      if (!refresh) focusTarget(target);
      return;
    }
  }
  scrollTo(0, 0);
}

function pushEntry(url, replace) {
  positions.set(mounted, [scrollX, scrollY]);
  history[replace ? 'replaceState' : 'pushState']({ krateEntry: ++sequence }, '', url);
  return sequence;
}

// Whether a URL or a link is on this site. The pages of a desktop app have a
// scheme of their own, whose origin engines do not agree on.
function onSite(url) {
  return url.protocol === location.protocol && url.host === location.host;
}

// A same-origin HTML response, followed through same-origin redirects (a
// trailing slash, say): its text and final URL.
function readDocument(response) {
  const at = new URL(response.url || location.href);
  if (!response.ok || !onSite(at) || !response.headers.get('content-type')?.includes('text/html')) throw new Error('Expected same-origin HTML');
  return response.text().then((text) => ({ text, url: response.redirected ? at : null }));
}

function fetchDocument(url, signal) {
  const key = url.href.split('#')[0];
  const hit = prefetched.get(key);
  prefetched.delete(key);
  if (hit && Date.now() - hit.at < 30000) return hit.doc;
  return fetch(url, { signal }).then(readDocument);
}

function prefetch(link) {
  const url = new URL(link.href, location.href);
  const key = url.href.split('#')[0];
  if (!onSite(url) || prefetched.has(key) || key === location.href.split('#')[0] || stays(new URL(url))) return;
  const doc = fetch(url, { headers: { 'X-Krate-Prefetch': '1' } }).then(readDocument);
  doc.catch(() => prefetched.delete(key));
  prefetched.set(key, { at: Date.now(), doc });
  // Its entry module loads too, so the navigation only swaps.
  doc.then(({ text: html }) => {
    const page = /data-krate-page="([^"]+)"/.exec(html)?.[1];
    if (page && page.startsWith(assets) && !document.querySelector(`link[rel=modulepreload][href="${page}"]`)) {
      const l = document.createElement('link');
      l.rel = 'modulepreload';
      l.href = page;
      document.head.append(l);
    }
  }, () => {});
}

// The page's own head elements (description, canonical, og:*, styles)
// follow it: those the next page lacks go, its new ones come in.
function syncHead(doc) {
  const next = [...doc.head.querySelectorAll(PAGE_HEAD)];
  const keep = new Set();
  for (const el of document.head.querySelectorAll(PAGE_HEAD)) {
    const same = next.find((n) => !keep.has(n) && n.isEqualNode(el));
    if (same) keep.add(same);
    else el.remove();
  }
  for (const el of next) if (!keep.has(el)) document.head.append(document.importNode(el, true));
}

// loading.tsx: shown when a navigation is still pending after a moment.
let loadingNodes = [];
let loadingTimer;
function beginLoading() {
  clearTimeout(loadingTimer);
  loadingTimer = setTimeout(() => {
    const tpl = document.querySelector('template[data-krate-loading]');
    if (!tpl || loadingNodes.length) return;
    const frag = tpl.content.cloneNode(true);
    loadingNodes = [...frag.childNodes];
    document.body.append(frag);
  }, LOADING_DELAY);
}
function endLoading() {
  clearTimeout(loadingTimer);
  for (const n of loadingNodes) n.remove();
  loadingNodes = [];
}
function syncLoading(doc) {
  for (const t of document.querySelectorAll('template[data-krate-loading]')) t.remove();
  const next = doc.querySelector('template[data-krate-loading]');
  if (next) document.getElementById('root').after(document.importNode(next, true));
}

// The next page's stylesheets are loaded before it is swapped in, so it is
// laid out (and its scroll position restored) with its styles; those both
// pages use stay. Returns `drop`, which removes the ones only the old page
// uses, and `undo`, which removes the added ones (a cancelled navigation).
async function syncStyles(doc) {
  const have = [...document.head.querySelectorAll('link[data-krate-style]')];
  const keep = new Set();
  const added = [];
  const loads = [];
  for (const n of doc.head.querySelectorAll('link[data-krate-style]')) {
    const old = have.find((h) => !keep.has(h) && h.getAttribute('href') === n.getAttribute('href'));
    if (old) {
      keep.add(old);
      continue;
    }
    const l = document.importNode(n, true);
    loads.push(new Promise((resolve) => { l.onload = l.onerror = resolve; }));
    document.head.append(l);
    keep.add(l);
    added.push(l);
  }
  await Promise.all(loads);
  return {
    drop: () => { for (const h of have) if (!keep.has(h)) h.remove(); },
    undo: () => { for (const l of added) l.remove(); },
  };
}

// The next page's inline boot scripts (the keyboard and ARIA enhancer of
// its CSS scopes) run as they would on a full load; each guards against
// running twice.
function runBoot(doc) {
  for (const s of doc.querySelectorAll('script[data-krate-boot]')) {
    const n = document.createElement('script');
    n.textContent = s.textContent;
    document.body.append(n);
    n.remove();
  }
}

function identity(host) {
  return JSON.stringify([host.dataset.island, host.dataset.key]);
}

// The server props of a host: a server component's props (on prerendered
// and per-request pages alike), else their hash. Per-render slot ref IDs
// are normalized so layout islands with server slots are kept across
// route changes (their slots are swapped in place by keepHost).
function serverProps(host) {
  const raw = host.getAttribute('data-krate-cap');
  if (raw != null) return raw.replace(/"__krateSlotRef":"[^"]*"/g, '"__krateSlotRef":""');
  return host.dataset.props;
}

// Puts `next`'s children into `live` and returns the live nodes it drops.
// A kept island host (`kept`: incoming host to live host) takes the place
// of its incoming copy, and the live elements on the path to one stay in
// place when the new markup has an element of the same tag there (their
// attributes follow the new markup): a kept island is never detached, so
// focus and selection in it survive.
function morph(live, next, kept, livePath, nextPath) {
  const pool = [...live.childNodes].filter((n) => livePath.has(n));
  const out = [];
  for (const n of [...next.childNodes]) {
    const host = kept.get(n);
    if (host) {
      keepHost(host, n, kept, livePath, nextPath);
      out.push(host);
      continue;
    }
    if (n.nodeType === 1 && nextPath.has(n)) {
      const i = pool.findIndex((l) => l.localName === n.localName && !kept.has(l));
      if (i !== -1) {
        const l = pool.splice(i, 1)[0];
        for (const a of [...l.attributes]) if (!n.hasAttribute(a.name)) l.removeAttribute(a.name);
        for (const { name, nodeValue: text } of [...n.attributes]) if (l.getAttribute(name) !== text) l.setAttribute(name, text);
        morph(l, n, kept, livePath, nextPath);
        out.push(l);
        continue;
      }
      morph(n, n, kept, livePath, nextPath);
      out.push(n);
      continue;
    }
    out.push(n);
  }
  const keep = new Set(out);
  const dropped = [...live.childNodes].filter((n) => !keep.has(n));
  let at = live.firstChild;
  for (const n of out) {
    while (at && !keep.has(at)) at = at.nextSibling;
    if (n === at) at = at.nextSibling;
    else live.insertBefore(n, at);
  }
  for (const n of dropped) n.remove();
  return dropped;
}

function keepHost(host, incoming, kept, livePath, nextPath) {
  host.__krateKeep = false;
  const cap = incoming.getAttribute('data-krate-cap');
  if (cap != null) host.setAttribute('data-krate-cap', cap);
  for (const s of Object.values(host.__krateSlots || {})) s.swap(incoming, (a, b) => morph(a, b, kept, livePath, nextPath));
}

function swap(next, changedPath) {
  const active = document.activeElement;
  const live = new Map();
  for (const host of root.querySelectorAll('krate-island[data-island]')) {
    if (!host.__krateHandle) continue;
    const key = identity(host);
    if (!live.has(key)) live.set(key, []);
    live.get(key).push(host);
  }
  const kept = new Map();
  for (const incoming of next.querySelectorAll('krate-island[data-island]')) {
    const host = live.get(identity(incoming))?.shift();
    if (host && (!changedPath || (serverProps(host) && serverProps(host) === serverProps(incoming)))) {
      host.__krateKeep = true;
      kept.set(incoming, host);
    }
  }
  // The page's disposal reaches a kept host but not what is in it: its
  // island keeps its components.
  for (const host of kept.values()) Object.defineProperty(host, 'childNodes', { configurable: true, get: () => [] });
  try {
    dispose();
  } finally {
    for (const host of kept.values()) delete host.childNodes;
  }
  const path = (n, stop, set) => {
    for (let p = n.parentNode; p && p !== stop; p = p.parentNode) set.add(p);
  };
  const livePath = new Set();
  const nextPath = new Set();
  for (const [incoming, host] of kept) {
    path(host, root, livePath);
    path(incoming, next, nextPath);
  }
  // Nodes directly under the root on a path are its children too.
  for (const n of root.childNodes) if (n.nodeType === 1 && [...kept.values()].some((h) => n === h || n.contains(h))) livePath.add(n);
  for (const n of next.childNodes) if (n.nodeType === 1 && [...kept.keys()].some((h) => n === h || n.contains(h))) nextPath.add(n);
  morph(root, next, kept, livePath, nextPath);
  for (const host of kept.values()) host.__krateKeep = false;
  return active;
}

// Where the focus is, to find it again in new markup: an element by its id,
// else the nth one that looks the same, and its selection.
const looks = (el) => [el.localName, ...['type', 'name', 'role', 'aria-label', 'placeholder', 'href'].map((a) => el.getAttribute(a))].join('\0');
const alike = (el, sig) => [...root.querySelectorAll(el.localName)].filter((e) => looks(e) === sig);
function markFocus() {
  const el = document.activeElement;
  if (!el || el === root || !root.contains(el)) return null;
  const sig = looks(el);
  let range = null;
  try { range = [el.selectionStart, el.selectionEnd]; } catch { /* a type without a selection */ }
  return { el, sig, at: alike(el, sig).indexOf(el), range };
}
function refocus({ el, sig, at, range }) {
  if (el.isConnected) {
    if (document.activeElement !== el) el.focus({ preventScroll: true });
    return true;
  }
  const same = document.getElementById(el.id);
  const next = same && root.contains(same) ? same : alike(el, sig)[at];
  if (!next) return false;
  next.focus({ preventScroll: true });
  if (range?.[0] != null) try { next.setSelectionRange(...range); } catch { /* as above */ }
  return document.activeElement === next;
}

function restoreFocus(active) {
  if (active && active !== document.body) {
    const target = active.isConnected ? active : root.querySelector('main, [role=main]') || root.querySelector('h1');
    if (!target) return;
    const temporary = !target.hasAttribute('tabindex') && target.tabIndex < 0;
    if (temporary) target.tabIndex = -1;
    target.focus({ preventScroll: true });
    if (temporary) target.addEventListener('blur', () => target.removeAttribute('tabindex'), { once: true });
  }
}

// The router state the runtime's navigation hooks read (Go's
// NavigationState), and its subscribers.
const base = assets.slice(0, -'/assets/'.length);
const listeners = new Set();
let status = 'idle';
function state() {
  const u = new URL(location.href);
  let pathname = u.pathname;
  if (base && (pathname === base || pathname.startsWith(base + '/'))) pathname = pathname.slice(base.length) || '/';
  return { url: u.href, pathname, search: u.search, hash: u.hash, status };
}
function setStatus(next) {
  status = next;
  const s = state();
  for (const fn of [...listeners]) {
    try { fn(s); } catch (e) { console.error(e); }
  }
}

// The link to the page gets aria-current="page" and data-krate-active="exact",
// one to a page above it data-krate-active="segment", as the server writes
// them (links.rs). An aria-current of the site's own stays.
const route = (path) => (base && (path === base || path.startsWith(base + '/')) ? path.slice(base.length) : path).replace(/\/+$/, '') || '/';
function mark(link) {
  const at = route(location.pathname);
  const to = onSite(link) ? route(link.pathname) : '';
  const was = link.getAttribute('data-krate-active');
  const now = !link.hasAttribute('href') ? '' : to === at ? 'exact' : to && to !== '/' && at.startsWith(to + '/') ? 'segment' : '';
  if (now === 'exact') {
    if (!link.hasAttribute('aria-current')) link.setAttribute('aria-current', 'page');
  } else if (was === 'exact' && link.getAttribute('aria-current') === 'page') link.removeAttribute('aria-current');
  if (now) link.setAttribute('data-krate-active', now);
  else if (was) link.removeAttribute('data-krate-active');
}
const markAll = () => document.querySelectorAll('a[data-krate-link]').forEach(mark);

// `viewTransitions: false` of the site's config, which the document carries.
const animates = (() => {
  try {
    return JSON.parse(document.getElementById('__krate_cfg__').textContent).viewTransitions !== false;
  } catch {
    return true;
  }
})();

function runMutation(mutate, animate) {
  if (!animate || !animates || typeof document.startViewTransition !== 'function' || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) {
    mutate();
    return Promise.resolve();
  }
  let ran = false;
  const once = () => {
    if (ran) return;
    ran = true;
    mutate();
  };
  try {
    const vt = document.startViewTransition(once);
    if (vt?.finished?.catch) vt.finished.catch(() => {});
    if (vt?.ready?.catch) vt.ready.catch(() => {});
    if (vt?.updateCallbackDone?.then) {
      return vt.updateCallbackDone.then(() => once(), () => once());
    }
  } catch { /* fall through */ }
  once();
  return Promise.resolve();
}

// Tells a screen reader the title of the page that came in. The region is
// there before its first text, or that is not read.
let region;
function announcer() {
  if (region?.isConnected) return region;
  region = document.createElement('div');
  region.id = '__krate-route-announcer';
  region.setAttribute('aria-live', 'assertive');
  region.setAttribute('aria-atomic', 'true');
  region.style.cssText = 'position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0';
  document.body.append(region);
  return region;
}
function announce() {
  announcer().textContent = document.title || root.querySelector('h1')?.textContent.trim() || location.pathname;
}

// Shows a URL of the page that is there: only the address changes.
function stay(url, push, key, opts = {}) {
  pending?.abort();
  endLoading();
  mounted = push ? pushEntry(url, opts.replace) : key;
  current = url;
  if (opts.scroll === false && !url.hash) positions.delete(mounted);
  else restore(url, mounted);
  setStatus('idle');
  dispatchEvent(new CustomEvent('krate:navigate-end', { detail: { url: location.href, status: 200 } }));
}

// Whether going to url leaves the page as it is: another fragment always
// does, another query when no document depends on it.
function stays(url) {
  // "/list" and "/list/" are one page, at the address it has.
  if (url.pathname.replace(/\/$/, '') !== current.pathname.replace(/\/$/, '')) return false;
  url.pathname = current.pathname;
  return (url.search === current.search && !!url.hash) || varies === '';
}

async function navigate(url, push, key, opts = {}) {
  const origin = location.href;
  pending?.abort();
  const controller = new AbortController();
  pending = controller;
  beginLoading();
  setStatus('loading');
  const asked = url.href;
  try {
    const fetched = await fetchDocument(url, controller.signal);
    // A redirect lands on its target: that is the URL the page is at.
    if (fetched.url) {
      fetched.url.hash = url.hash;
      url = fetched.url;
    }
    const doc = new DOMParser().parseFromString(fetched.text, 'text/html');
    if (controller.signal.aborted) return;
    const data = doc.querySelector(selector)?.dataset;
    const page = data?.kratePage;
    const samePage = current.pathname === url.pathname;
    const next = doc.getElementById('root');
    if (!next || (page && !page.startsWith(assets))) throw new Error('Missing page root');
    restoreHosts(next);
    // A page with nothing to hydrate has no entry: it is swapped in as it is.
    // The same built page behind another query: nothing to swap.
    if (samePage && varies === 'url' && page === shown && data.krateVaries === 'url' && !opts.refresh) {
      endLoading();
      return stay(url, push, key, opts);
    }
    const entry = page ? await import(page) : null;
    if (controller.signal.aborted || location.href !== (push ? origin : asked)) return;
    const styles = await syncStyles(doc);
    if (controller.signal.aborted || location.href !== (push ? origin : asked)) {
      styles.undo();
      return;
    }
    mounted = push ? pushEntry(url, opts.replace) : key;
    if (!push && url.href !== asked) history.replaceState(history.state, '', url);
    let active;
    const focused = samePage ? markFocus() : null;
    const animate = opts.animate !== false && !samePage;
    await runMutation(() => {
      document.title = doc.title;
      syncHead(doc);
      syncLoading(doc);
      endLoading();
      active = swap(next, !samePage);
      styles.drop();
      runBoot(doc);
      current = url;
      shown = page;
      varies = data ? data.krateVaries ?? '' : 'page';
      dispose = entry ? entry.mount() : () => {};
      markAll();
    }, animate);
    if (!samePage) announce();
    if (!focused || !refocus(focused)) restoreFocus(active);
    if (opts.scroll === false && !url.hash) positions.delete(mounted);
    else restore(url, mounted, opts.refresh);
    dispatchEvent(new CustomEvent('krate:navigate-end', { detail: { url: location.href, status: 200 } }));
  } catch {
    endLoading();
    if (!controller.signal.aborted && (location.href === origin || location.href === asked)) location.assign(url.href);
  } finally {
    if (pending === controller) {
      pending = undefined;
      setStatus('idle');
    }
  }
}

function withBase(u) {
  return base && u.charCodeAt(0) === 47 && u.charCodeAt(1) !== 47 ? base + u : u;
}

function go(u, replace, opts = {}) {
  const url = new URL(withBase(String(u)), location.href);
  if (!onSite(url)) {
    location[replace ? 'replace' : 'assign'](url.href);
    return Promise.resolve();
  }
  const here = stays(url);
  // The URL the page is at adds no history entry.
  const to = { replace: replace || url.href === current.href, scroll: opts.scroll !== false };
  if (here) {
    stay(url, true, undefined, to);
    return Promise.resolve();
  }
  return navigate(url, true, undefined, to);
}

// The router the runtime's useRouter() and navigation hooks use (Go's
// live router, Symbol.for('krate.router')). refresh() fetches the page
// again and swaps it in place: islands are kept, paired by id and key.
const api = {
  push: (u, o) => go(u, false, o),
  replace: (u, o) => go(u, true, o),
  refresh() {
    const url = new URL(location.href);
    prefetched.delete(url.href.split('#')[0]);
    return navigate(url, false, mounted, { scroll: false, refresh: true });
  },
  prefetch(u) {
    prefetch({ href: new URL(withBase(String(u)), location.href).href });
    return Promise.resolve();
  },
  back: () => history.back(),
  forward: () => history.forward(),
  subscribe(fn) {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  getState: state,
  mark,
  invalidate(u) {
    if (u) prefetched.delete(new URL(withBase(String(u)), location.href).href.split('#')[0]);
    else prefetched.clear();
  },
};

// Called by the boot module once the first page is mounted: `initial`
// disposes it, `trigger` is the interaction that loaded the router.
export function start(initial, trigger) {
  dispose = initial;
  globalThis[Symbol.for('krate.router')] = api;
  // Links the page made before the router was there.
  markAll();
  dispatchEvent(new Event('krate:router-ready'));
  announcer();
  history.scrollRestoration = 'manual';
  history.replaceState({ ...history.state, krateEntry: mounted }, '');
  document.addEventListener('click', (event) => {
    if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const link = event.target.closest?.('a[href]');
    if (!link || link.hasAttribute('download') || link.hasAttribute('data-krate-external') ||
        link.relList.contains('external') || (link.target && link.target !== '_self')) return;
    const url = new URL(link.href, location.href);
    if (!onSite(url)) return;
    event.preventDefault();
    // A link to the page itself does not add a history entry.
    const here = stays(url);
    const same = url.pathname === current.pathname && url.search === current.search;
    const opts = { replace: link.hasAttribute('data-krate-replace') || (same && !url.hash), scroll: link.getAttribute('data-krate-scroll') !== 'false' };
    if (here) stay(url, true, undefined, opts);
    else navigate(url, true, undefined, opts);
  });
  // Links prefetch their page on hover or focus.
  let hoverTimer;
  const intent = (event) => {
    const link = event.target.closest?.('a[data-prefetch]');
    if (!link) return;
    clearTimeout(hoverTimer);
    hoverTimer = setTimeout(() => prefetch(link), event.type === 'focusin' ? 0 : PREFETCH_DELAY);
  };
  document.addEventListener('pointerover', intent);
  document.addEventListener('focusin', intent);
  document.addEventListener('pointerout', () => clearTimeout(hoverTimer));
  if (trigger?.target) intent(trigger);
  addEventListener('popstate', () => {
    pending?.abort();
    positions.set(mounted, [scrollX, scrollY]);
    const next = new URL(location.href);
    let key = history.state?.krateEntry;
    if (key == null) {
      key = ++sequence;
      history.replaceState({ ...history.state, krateEntry: key }, '');
    } else {
      sequence = Math.max(sequence, key);
    }
    const same = current.pathname === next.pathname && current.search === next.search;
    if (same || stays(next)) stay(next, false, key);
    else navigate(next, false, key);
  });
  return api;
}
