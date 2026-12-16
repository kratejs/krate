// Island hosts in Krate pages ("krate:islands").
//
// An island is a <krate-island data-island=ID> element. The server writes
// it with the island's server-rendered content (data-ssr) or a fallback;
// the page's code adopts it in place and the island's tier entry mounts
// into it when loaded. Props are a getter: it runs in an effect, so the
// island re-renders with new props when the signals it reads change.

import { createEffect, insertAt, krateGetOwner, krateSetOwner, onCleanup, untrack } from 'krate:runtime';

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

function start(id, tier, props, node) {
  const owner = krateGetOwner();
  const load = entries[tier];
  if (!load) return;
  let gone = false;
  let handle = null;
  const prev = krateSetOwner(owner);
  try {
    onCleanup(() => {
      gone = true;
      if (handle) handle.unmount();
    });
  } finally {
    krateSetOwner(prev);
  }
  load().then((m) => {
    if (gone) return;
    const p = krateSetOwner(owner);
    try {
      createEffect(() => {
        const next = props();
        untrack(() => {
          if (handle) handle.update(next);
          else handle = m.mount(id, node, next);
        });
      });
    } finally {
      krateSetOwner(p);
    }
  });
}

/** An island of the page: adopts its server host or creates one. */
export function island(id, tier, props) {
  return {
    __ka: 1,
    mount() {
      const h = host(id);
      start(id, tier, props, h);
      return h;
    },
    adopt(c) {
      const n = c.next;
      if (n && n.nodeType === 1 && n.localName === 'krate-island' && n.getAttribute('data-island') === id) {
        c.next = n.nextSibling;
        start(id, tier, props, n);
        return;
      }
      const h = host(id);
      insertAt(c, h);
      start(id, tier, props, h);
    },
  };
}
