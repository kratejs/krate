// The entry module can be mounted repeatedly, including on history traversal.
const selector = 'body > script[type=module][data-krate-page]';
const root = document.getElementById('root');
const script = document.querySelector(selector);
let dispose;
let pending;
let current = new URL(location.href);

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
  if (active?.isConnected && active !== document.body) active.focus({ preventScroll: true });
}

async function navigate(url, push) {
  pending?.abort();
  const controller = new AbortController();
  pending = controller;
  try {
    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok || response.redirected || !response.headers.get('content-type')?.includes('text/html')) throw new Error('Expected same-origin HTML');
    const doc = new DOMParser().parseFromString(await response.text(), 'text/html');
    const page = doc.querySelector(selector)?.dataset.kratePage;
    const next = doc.getElementById('root');
    if (!next || !page || !page.startsWith('/assets/')) throw new Error('Missing page entry');
    const entry = await import(page);
    if (controller.signal.aborted) return;
    if (push) history.pushState(null, '', url);
    for (const link of document.head.querySelectorAll('link[data-krate-style]')) link.remove();
    document.head.append(...doc.head.querySelectorAll('link[data-krate-style]'));
    document.title = doc.title;
    swap(next, current.pathname !== url.pathname);
    current = url;
    dispose = entry.mount();
    if (url.hash) document.getElementById(decodeURIComponent(url.hash.slice(1)))?.scrollIntoView();
    else if (push) scrollTo(0, 0);
  } catch {
    if (!controller.signal.aborted) location.assign(url.href);
  }
}

async function start() {
  const entry = await import(script.dataset.kratePage);
  dispose = entry.mount();
  document.addEventListener('click', (event) => {
    if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const link = event.target.closest?.('a[href]');
    if (!link || link.hasAttribute('download') || link.hasAttribute('data-krate-external') ||
        link.relList.contains('external') || (link.target && link.target !== '_self')) return;
    const url = new URL(link.href, location.href);
    if (url.origin !== location.origin || !/^https?:$/.test(url.protocol)) return;
    if (url.pathname === location.pathname && url.search === location.search && url.hash) return;
    event.preventDefault();
    navigate(url, true);
  });
  addEventListener('popstate', () => {
    const next = new URL(location.href);
    if (current.pathname !== next.pathname || current.search !== next.search) navigate(next, false);
  });
}

start();
