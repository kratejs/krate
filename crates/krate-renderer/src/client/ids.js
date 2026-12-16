
// Ids (appended to the client helpers; see PRELUDE in client/mod.rs).
//
// React's server renderer derives each useId from the component's position
// in the tree, and React's client computes the same id while hydrating, so
// the markup keeps its ids. krate-ir writes the server ids in useId call
// order; the hydration entry hands them over and the components, which run
// in the same order while they adopt the markup, take them in turn.
// Components mounted later get React's client format.

let krateServerIds = null;
let krateClientIds = 0;

/** useId */
export function krateUseId() {
  if (krateServerIds && krateServerIds.length > 0) return krateServerIds.shift();
  return '_r_' + (krateClientIds++).toString(32) + '_';
}

/** Runs `hydrate` with the page's server ids for the useId calls it makes. */
export function krateHydrateIds(ids, hydrate) {
  krateServerIds = ids.slice();
  try {
    return hydrate();
  } finally {
    krateServerIds = null;
  }
}
