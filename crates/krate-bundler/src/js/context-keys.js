// Context across islands ("krate:context-keys"), as Go's islandcontext.go.
//
// In a server tree a client provider and the client components inside its
// server children are separate islands: the children arrive as HTML and each
// nested island mounts on its own. Next.js renders them as one React tree, so
// the nested components see the provider's context. Krate carries the context
// across the island boundary instead:
//
// - The build keys every createContext call site of the island code (a hash
//   of the module path and the call's index; see context_keys.rs): each
//   context is tagged with its site and listed on the global object. The
//   Preact and the real React copy of a module key the same context alike;
//   Radix creates all its contexts at one call site and tells them apart by
//   displayName.
// - The slot of a Preact island records the providers above it (the legacy
//   context map Preact passes to function components). A Preact island nested
//   in the slot mounts under the same providers, so it shares their instances
//   and updates. A real React island re-provides its own copy of each keyed
//   context with the value the Preact tree holds, following changes.
// - On the server a boundary renders before its server children, so the
//   values in scope at each slot render the nested islands too.

const G = globalThis;
const VALUE = 'value';
const reg = { preact: [], react: [], krate: [] };
let seen = 0;

/** The keyed contexts of a world: React's carry $$typeof, Preact's a string id. */
function world(name) {
  const all = G.__krateContexts || [];
  for (; seen < all.length; seen++) {
    const c = all[seen];
    if (c.__krateWorld === 'krate') reg.krate.push(c);
    else if (c.$$typeof) reg.react.push(c);
    else {
      for (const p in c) {
        if (typeof c[p] === 'string' && c[p].indexOf('__cC') === 0) {
          reg.preact.push(c);
          break;
        }
      }
    }
  }
  return reg[name];
}

function keyOf(c) {
  return c && typeof c.__krateSite === 'string' ? c.__krateSite + '|' + (typeof c.displayName === 'string' ? c.displayName : '') : null;
}

/** The one context of a world with key k (none when two share it). */
function unique(list, k) {
  let hit = null;
  for (const c of list) {
    if (keyOf(c) === k) {
      if (hit) return null;
      hit = c;
    }
  }
  return hit;
}

const byId = new Map();
function contextById(id) {
  if (byId.has(id)) return byId.get(id);
  for (const c of world('preact')) {
    for (const p in c) {
      if (c[p] === id) {
        byId.set(id, c);
        return c;
      }
    }
  }
  return null;
}

/**
 * The keyed contexts of a Preact legacy context map (context id to provider
 * instance): { k, c, p } with the key, the context and the provider.
 */
export function forwarded(map) {
  const out = [];
  if (!map || typeof map !== 'object') return out;
  for (const id in map) {
    const inst = map[id];
    const c = contextById(id);
    const k = keyOf(c);
    if (!k || !inst || !inst.props || unique(world('preact'), k) !== c) continue;
    out.push({ k, c, p: inst });
  }
  return out;
}

/** node under a Provider of world's own copy of each forwarded context. */
export function provide(name, h, node, fwd) {
  for (let i = 0; fwd && i < fwd.length; i++) {
    const c = unique(world(name), fwd[i].k);
    // A computed key: the build's lean runtime scan reads written-out
    // keys, and this module ships with async pages that bind no field.
    if (c) node = h(c.Provider || c, { [VALUE]: fwd[i].v }, node);
  }
  return node;
}

/** The scope of the slot el is in: { ctx, vals, subs }. */
export function scopeOf(el) {
  for (let n = el; n; n = n.parentNode) if (n.__krateScope) return n.__krateScope;
  return null;
}

export function scopeSet(s, vals) {
  s.vals = vals;
  s.subs.slice().forEach((f) => f());
}

export function scopePut(s, k, v) {
  for (let i = 0; i < s.vals.length; i++) {
    if (s.vals[i].k === k) {
      if (Object.is(s.vals[i].v, v)) return;
      const next = s.vals.slice();
      next[i] = { k, v };
      return scopeSet(s, next);
    }
  }
  scopeSet(s, s.vals.concat([{ k, v }]));
}

export function scopeSubscribe(s) {
  return (f) => {
    s.subs.push(f);
    return () => {
      const i = s.subs.indexOf(f);
      if (i !== -1) s.subs.splice(i, 1);
    };
  };
}

/** The Krate context with key k, if the page has exactly one. */
export function krateContext(k) {
  return unique(world('krate'), k);
}
