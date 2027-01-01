
// A skipped subtree must not consume the ids of unrelated hook sites.
let krateServerIds = null;
let krateClientIds = 0;
let krateNextId = () => (krateClientIds++).toString(32);

/** The ids of a page without this runtime, for a part that has it. */
export function krateShareIds(ids, next) {
  krateServerIds = ids;
  krateNextId = next;
}

export function krateUseId(site) {
  const queue = krateServerIds?.get(site);
  if (queue?.length) return queue.pop();
  return '_r_' + krateNextId() + '_';
}

export function krateHydrateIds(ids, hydrate) {
  const previous = krateServerIds;
  const sites = new Map();
  for (let i = ids.length - 1; i >= 0; i--) {
    const [site, id] = ids[i].split(':');
    if (!sites.has(site)) sites.set(site, []);
    sites.get(site).push(id);
  }
  krateServerIds = sites;
  try {
    return hydrate();
  } finally {
    krateServerIds = previous;
  }
}
