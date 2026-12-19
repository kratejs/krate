// Island hosts in Krate pages ("krate:islands").
//
// An island is a <krate-island data-island=ID> element. The server writes
// it with the island's server-rendered content (data-ssr) or a fallback;
// the page's code adopts it in place and the island's tier entry mounts
// into it when loaded. Props are a getter: it runs in an effect, so the
// island re-renders with new props when the signals it reads change.

import { createEffect, disposeNode, insertAt, krateGetOwner, krateSetOwner, krateTrackNode, untrack } from 'krate:runtime';

let entries = {};

/** The loaders of the page's island entries, by tier. */
export function setIslandEntries(e) {
  entries = e;
}

function host(id) {
  const h = document.createElement('krate-island');
  h.setAttribute('data-island', id);
  h.style.display = 'contents';
  return h;
}

function start(id, tier, props, node, schedule) {
  const owner = krateGetOwner();
  const load = entries[tier];
  if (!load) return;
  let gone = false;
  let handle = node.__krateHandle;
  let cancel;
  let stop;
  krateTrackNode(node, () => {
    gone = true;
    cancel?.();
    stop?.();
    if (!node.__krateKeep) {
      handle?.unmount();
      delete node.__krateHandle;
    }
  });
  const mount = () => load().then((m) => {
    if (gone) return;
    const p = krateSetOwner(owner);
    try {
      stop = createEffect(() => {
        const next = props();
        untrack(() => {
          if (handle) handle.update(next);
          else node.__krateHandle = handle = m.mount(id, node, next);
        });
      });
    } finally {
      krateSetOwner(p);
    }
  });
  if (handle) mount();
  else if (schedule === 'idle' && window.requestIdleCallback) {
    const task = requestIdleCallback(mount, { timeout: 2000 });
    cancel = () => cancelIdleCallback(task);
  } else if (schedule === 'idle') {
    const task = setTimeout(mount, 1);
    cancel = () => clearTimeout(task);
  } else if (schedule === 'visible' && window.IntersectionObserver) {
    const observer = new IntersectionObserver((records) => {
      if (!gone && records.some((r) => r.isIntersecting)) {
        observer.disconnect();
        mount();
      }
    });
    // The host uses display:contents, so observe rendered children.
    const targets = Array.from(node.children);
    if (!targets.length) {
      node.style.display = 'block';
      targets.push(node);
    }
    for (const target of targets) observer.observe(target);
    cancel = () => observer.disconnect();
  } else mount();
}

/** An island of the page: adopts its server host or creates one. */
export function island(id, tier, props, schedule) {
  return {
    __ka: 1,
    mount() {
      const h = host(id);
      start(id, tier, props, h, schedule);
      return h;
    },
    adopt(c) {
      const n = c.next;
      if (n && n.nodeType === 1 && n.localName === 'krate-island' && n.getAttribute('data-island') === id) {
        c.next = n.nextSibling;
        start(id, tier, props, n, schedule);
        return;
      }
      const h = host(id);
      insertAt(c, h);
      start(id, tier, props, h, schedule);
    },
  };
}

/**
 * Starts an island whose host is already in the document, outside any
 * Krate tree: the islands of a server component (see the async page entry).
 */
export function startHost(id, tier, props, node, schedule) {
  start(id, tier, props, node, schedule);
}


/**
 * The server children of a Krate island's host (the <krate-children> its
 * server component wrote), or null: what the island places where its
 * children go. It is one node, moved and never rebuilt, so what is in it
 * (server markup and islands) keeps its state when the island hides and
 * shows it. Bindings do not dispose inside it; the islands in it start
 * here and end with the host.
 */
export function slot(host) {
  let el = null;
  for (const c of host.querySelectorAll('krate-children')) {
    if (c.parentElement && c.parentElement.closest('krate-island') === host) {
      el = c;
      break;
    }
  }
  if (!el) return null;
  Object.defineProperty(el, 'childNodes', { configurable: true, get: () => [] });
  krateTrackNode(host, () => {
    delete el.childNodes;
    disposeNode(el);
  });
  const prev = krateSetOwner(null);
  try {
    for (const h of el.querySelectorAll('krate-island[data-krate-cap]')) {
      if (h.parentElement.closest('krate-island, krate-children') !== el) continue;
      const d = JSON.parse(h.getAttribute('data-krate-cap'));
      start(h.getAttribute('data-island'), d.t, () => (d.t === 'krate' ? d : d.c), h, d.s);
    }
  } finally {
    krateSetOwner(prev);
  }
  const place = () => {
    el.removeAttribute('hidden');
    return el;
  };
  return {
    __ka: 1,
    mount() {
      return place();
    },
    adopt(c) {
      if (c.next === el) {
        c.next = el.nextSibling;
        place();
        return;
      }
      insertAt(c, place());
    },
  };
}
