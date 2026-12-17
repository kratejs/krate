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
let sequence = history.state?.krateEntry ?? 0;
let mounted = sequence;

function restore(url, key) {
  const pos = positions.get(key);
  if (pos) return scrollTo(...pos);
  if (url.hash) {
    let name = url.hash.slice(1);
    try { name = decodeURIComponent(name); } catch { /* use the literal fragment */ }
    const target = document.getElementById(name);
    if (target) return target.scrollIntoView();
  }
  scrollTo(0, 0);
}

function pushEntry(url) {
  positions.set(mounted, [scrollX, scrollY]);
  history.pushState({ krateEntry: ++sequence }, '', url);
  return sequence;
}

function identity(host) {
  return JSON.stringify([host.dataset.island, host.dataset.key]);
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
  const pairs = [];
  for (const incoming of next.querySelectorAll('krate-island[data-island]')) {
    const host = live.get(identity(incoming))?.shift();
    if (host && (!changedPath || (host.dataset.props && host.dataset.props === incoming.dataset.props))) {
      host.__krateKeep = true;
      pairs.push([host, incoming]);
    }
  }
  dispose();
  for (const [host, incoming] of pairs) {
    host.__krateKeep = false;
    incoming.replaceWith(host);
  }
  root.replaceChildren(...next.childNodes);
  return active;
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

async function navigate(url, push, key) {
  const origin = location.href;
  pending?.abort();
  const controller = new AbortController();
  pending = controller;
  try {
    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok || response.redirected || !response.headers.get('content-type')?.includes('text/html')) throw new Error('Expected same-origin HTML');
    const doc = new DOMParser().parseFromString(await response.text(), 'text/html');
    if (controller.signal.aborted) return;
    const page = doc.querySelector(selector)?.dataset.kratePage;
    const next = doc.getElementById('root');
    if (!next || !page || !page.startsWith(assets)) throw new Error('Missing page entry');
    const entry = await import(page);
    if (controller.signal.aborted || location.href !== (push ? origin : url.href)) return;
    mounted = push ? pushEntry(url) : key;
    for (const link of document.head.querySelectorAll('link[data-krate-style]')) link.remove();
    document.head.append(...doc.head.querySelectorAll('link[data-krate-style]'));
    document.title = doc.title;
    const active = swap(next, current.pathname !== url.pathname);
    current = url;
    dispose = entry.mount();
    restoreFocus(active);
    restore(url, mounted);
  } catch {
    if (!controller.signal.aborted && (location.href === origin || location.href === url.href)) location.assign(url.href);
  }
}

async function start() {
  history.scrollRestoration = 'manual';
  history.replaceState({ ...history.state, krateEntry: mounted }, '');
  const entry = await import(script.dataset.kratePage);
  dispose = entry.mount();
  document.addEventListener('click', (event) => {
    if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const link = event.target.closest?.('a[href]');
    if (!link || link.hasAttribute('download') || link.hasAttribute('data-krate-external') ||
        link.relList.contains('external') || (link.target && link.target !== '_self')) return;
    const url = new URL(link.href, location.href);
    if (url.origin !== location.origin || !/^https?:$/.test(url.protocol)) return;
    event.preventDefault();
    if (url.pathname === current.pathname && url.search === current.search && url.hash) {
      pending?.abort();
      mounted = pushEntry(url);
      current = url;
      restore(url, mounted);
      return;
    }
    navigate(url, true);
  });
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
    if (current.pathname !== next.pathname || current.search !== next.search) {
      navigate(next, false, key);
    } else {
      mounted = key;
      current = next;
      restore(next, key);
    }
  });
}

start();
