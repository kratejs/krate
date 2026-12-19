// The server render of a real React island of a server component
// ("krate:island-ssr-react"). Each slot renders as a placeholder the page's
// renderer replaces with the slot's markup. In a slot of a Preact island
// it renders under its own copy of each context the Preact tree provides
// there (see krate:context-keys).

import { createElement } from 'react';
import { renderToString } from 'react-dom/server';
import { islandTree } from 'krate:island-react-tree';
import { provide } from 'krate:context-keys';

function revive(v) {
  if (Array.isArray(v)) return v.map(revive);
  if (v && typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype) {
    if (typeof v.__krateSlotRef === 'string') return createElement('krate-slot', { 'data-id': v.__krateSlotRef });
    const out = {};
    for (const k in v) out[k] = revive(v[k]);
    return out;
  }
  return v;
}

/**
 * Renders island I with its props (use n of island id). A Suspense boundary
 * that did not finish would make the browser switch to a client render:
 * such a render is dropped (null).
 */
export function renderReact(I, id, props, n, outer) {
  const prefix = id + '-' + n + '-';
  let node = islandTree(I, revive(props), null);
  if (outer && outer.fwd) node = provide('react', createElement, node, outer.fwd);
  const html = renderToString(node, { identifierPrefix: prefix });
  return html.includes('<!--$!-->') || html.includes('<!--$?-->') ? null : { html, prefix };
}
