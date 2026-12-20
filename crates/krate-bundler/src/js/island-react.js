// Mounting real React islands ("krate:island-react"), shared by the React
// island entries of every page. A host the build rendered (data-ssr) is
// hydrated: React adopts the server markup. Any other host holds its
// fallback until React mounts and replaces it.
//
// data-id-prefix is the identifierPrefix the server rendered the island
// with: useId gives the same ids on both sides, and the roots of a page
// never share ids.
//
// The server parts of an island of a server component (its children, a JSX
// prop) are slots: the server rendered each in a <krate-children
// data-krate-slot> where the island put it, or in a <template
// data-krate-slot> in the host when it did not. The island renders the same
// element with that markup, which React leaves alone, so the nodes and the
// islands in them stay. In a slot of a Preact island it re-provides its own
// copy of each context the Preact tree provides there, following changes
// (see krate:context-keys).

import { createElement, useMemo, useSyncExternalStore } from 'react';
import { createRoot, hydrateRoot } from 'react-dom/client';
import { islandTree } from 'krate:island-react-tree';
import { provide, scopeOf, scopeSubscribe } from 'krate:context-keys';

/** The markup of each slot of the host, by id; waiting templates go. */
function slotMarkup(host) {
  const out = {};
  const walk = (host.ownerDocument || document).createTreeWalker(host, 1, {
    acceptNode: (n) => (n !== host && n.localName === 'krate-island' ? 2 : 1),
  });
  const waiting = [];
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const id = n.getAttribute('data-krate-slot');
    if (id == null) continue;
    out[id] = n.innerHTML;
    if (n.localName === 'template') waiting.push(n);
  }
  // React would read them as server markup of its own.
  for (const t of waiting) t.remove();
  return out;
}

function revive(v, slots) {
  if (Array.isArray(v)) return v.map((x) => revive(x, slots));
  if (v && typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype) {
    if (typeof v.__krateSlotRef === 'string') {
      const id = v.__krateSlotRef;
      return createElement('krate-children', {
        style: { display: 'contents' },
        'data-krate-slot': id,
        suppressHydrationWarning: true,
        dangerouslySetInnerHTML: { __html: slots[id] || '' },
      });
    }
    const out = {};
    for (const k in v) out[k] = revive(v[k], slots);
    return out;
  }
  return v;
}

function ScopeRoot(p) {
  const s = p.s;
  const sub = useMemo(() => scopeSubscribe(s), [s]);
  const vals = useSyncExternalStore(sub, () => s.vals, () => s.vals);
  return provide('react', createElement, p.children, vals);
}

export function mountWith(Island, host, props) {
  let slots = slotMarkup(host);
  const swaps = (host.__krateSlots ||= {});
  swaps.__react = {
    swap(incoming) {
      slots = slotMarkup(incoming);
      host.__krateSlotsSwapped = true;
    },
  };
  const scope = scopeOf(host);
  const tree = (p) => {
    const node = islandTree(Island, revive(p, slots), host);
    return scope ? createElement(ScopeRoot, { s: scope }, node) : node;
  };
  const options = {};
  const prefix = host.getAttribute('data-id-prefix');
  if (prefix) options.identifierPrefix = prefix;
  let root;
  if (host.hasAttribute('data-ssr')) root = hydrateRoot(host, tree(props), options);
  else {
    host.textContent = '';
    root = createRoot(host, options);
    root.render(tree(props));
  }
  return {
    update(p) {
      root.render(tree(p));
    },
    unmount() {
      if (host.__krateSlots) delete host.__krateSlots.__react;
      root.unmount();
    },
  };
}
