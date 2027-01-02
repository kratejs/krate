// The signals of modules that pages with different runtimes have together (see
// share.rs). Their values are here; the page that is shown has signals of its
// own runtime for them, made when it first asks for one.

// What the page's runtime gives: signal, memo, untrack, owner, root.
let tier;

export const use = (now) => {
  tier = now;
};

// What a component makes belongs to its page.
const inside = () => tier && tier.owner();

export function createSignal(value) {
  if (inside()) return tier.signal(value);
  let at;
  let get;
  let set;
  const now = () => {
    if (at === tier) return;
    at = tier;
    const v = value;
    [get, set] = tier.root(() => tier.signal(v));
  };
  return [
    () => {
      if (!tier) return value;
      now();
      return get();
    },
    (next) => {
      value = typeof next === 'function' ? next(value) : next;
      if (!tier) return;
      now();
      const v = value;
      set(() => v);
    },
  ];
}

export function createMemo(fn) {
  if (inside()) return tier.memo(fn);
  let at;
  let get;
  return () => {
    if (!tier) return fn();
    if (at !== tier) {
      at = tier;
      get = tier.root(() => tier.memo(fn));
    }
    return get();
  };
}

export const untrack = (fn) => (tier ? tier.untrack(fn) : fn());
