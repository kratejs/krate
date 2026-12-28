// The server render of a Preact island of a server component
// ("krate:island-ssr-preact"). Each slot (a server part of the island, see
// islands-server.js) renders as a placeholder the page's renderer replaces
// with the slot's markup, and records the context the island provides
// there: the legacy context map, and the keyed values for React islands.
// An island in a slot renders under the providers of that slot.

import { h } from 'preact';
import render from 'preact-render-to-string';
import 'krate:preact-action-forms';
import { forwarded } from 'krate:context-keys';

function Slot(p, map) {
  p.scopes[p.id] = { map, fwd: forwarded(map).map((e) => ({ k: e.k, v: e.p.props.value })) };
  return h('krate-slot', { 'data-id': p.id });
}

function ScopeRoot(p) {
  const map = p.map;
  this.getChildContext = () => map;
  return p.children;
}

function revive(v, scopes) {
  if (Array.isArray(v)) return v.map((x) => revive(x, scopes));
  if (v && typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype) {
    if (typeof v.__krateSlotRef === 'string') return h(Slot, { id: v.__krateSlotRef, scopes });
    const out = {};
    for (const k in v) out[k] = revive(v[k], scopes);
    return out;
  }
  return v;
}

/**
 * Renders island I with its props (use n of island id): its markup, the
 * id prefix past the first use (Preact's useId mask: the island id and the
 * use's ordinal) and the scope of each slot.
 */
export function renderPreact(I, id, props, n, outer) {
  const mask = id + '-' + n;
  return { ...renderMasked(I, props, mask, outer), prefix: n ? mask : '' };
}

/** renderPreact() with the id mask given: the markup and the slot scopes. */
export function renderMasked(I, props, mask, outer) {
  const scopes = {};
  let root = h(I, revive(props, scopes));
  if (outer && outer.map) root = h(ScopeRoot, { map: outer.map }, root);
  root.__m = [mask, 0];
  return { html: render(root), scopes };
}
