import {
  el, hide, insertAt, krateGetOwner, krateHosted, own, part, place, removeRest, suspending, untrack, within,
} from 'krate:compact';
import { krateRefsBatch, krateRefsCommit } from 'krate:dist/refs.js';
import { createBoundary, isInTransition, noteFallbackShown } from 'krate:dist/suspense.js';

export {
  createDeferredValue, isInTransition, runAsyncTransition, startTransition, useDeferredValue, useTransition,
} from 'krate:dist/suspense.js';

// Suspense, lazy and use(). What is around a place is in its scope's list, as
// contexts are; `off` tells that a boundary shows its fallback.

const HERE = {};

function near(at) {
  let g = at && at.given;
  while (g && g.ctx !== HERE) g = g.up;
  return g && g.get;
}

// A read of a pending promise throws one.
class Waits {
  constructor(t) {
    this.thenable = t;
  }
}
const waiting = (err) => !!err && typeof err === 'object' && !!err.thenable && typeof err.thenable.then === 'function';

function track(t) {
  if (t.status) return t;
  t.status = 'pending';
  t.then(
    (v) => {
      t.status = 'fulfilled';
      t.value = v;
    },
    (e) => {
      t.status = 'rejected';
      t.reason = e;
    },
  );
  return t;
}

function valueOf(t) {
  if (t.status === 'fulfilled') return t.value;
  if (t.status === 'rejected') throw t.reason;
  throw new Waits(t);
}

/** React's use(): a context's value, or a promise's. */
export function use(v) {
  if (v && typeof v.useContext === 'function') return v.useContext();
  return v && typeof v.then === 'function' ? valueOf(track(v)) : v;
}

/** React.lazy */
export function lazy(load) {
  let payload;
  return (props) => {
    const mod = valueOf((payload ||= track(load())));
    return el(mod && typeof mod === 'object' && 'default' in mod ? mod.default : mod, props);
  };
}

// While the server's content becomes live, what waits stops all of it: that
// starts again when the promise settles, over the same nodes, as in React.
let strict = false;

function strictly(on, fn) {
  const was = strict;
  strict = on;
  try {
    return fn();
  } finally {
    strict = was;
  }
}

// Runs `fn` later as if it ran here.
const later = (fn) => {
  const at = krateGetOwner();
  return krateHosted(() => within(at, () => strictly(false, () => untrack(() => krateRefsBatch(fn)))));
};

const comment = () => document.createComment('');

function clear(from, to) {
  while (from && from !== to) {
    const next = from.nextSibling;
    from.remove();
    from = next;
  }
}

const waits = {
  mount(at, go) {
    const b = near(at);
    if (b && b.off) b.mounts.push(go);
    else if (b) waits.mount(b.up, go);
    else go();
  },

  // A component that waits is two comments until it can render.
  place(run, c) {
    if (strict) return run(c);
    const before = c.next ? c.next.previousSibling : c.parent.lastChild;
    const b = near(krateGetOwner());
    let e;
    let dead;
    let s;
    const attempt = (c) => {
      try {
        run(c);
      } catch (err) {
        if (!waiting(err)) throw err;
        if (e) clear(s.nextSibling, e);
        else {
          clear(before ? before.nextSibling : c.parent.firstChild, c.next);
          s = insertAt(c, comment());
          e = insertAt(c, comment());
          own(() => (dead = true));
        }
        err.thenable.then(again, again);
        if (b) b.suspend(err.thenable, isInTransition());
      }
    };
    const again = later(() => {
      if (!dead && e.parentNode) attempt({ parent: e.parentNode, next: e, end: e, again: true });
    });
    attempt(c);
  },

  read(thrown, set) {
    if (strict || !waiting(thrown)) throw thrown;
    const t = thrown.thenable;
    const b = near(krateGetOwner());
    const again = () => set((n) => n + 1);
    t.then(again, again);
    if (b) b.suspend(t, isInTransition());
  },
};
suspending(waits);

/**
 * `<Suspense fallback>`: while something in it waits, the content is out of
 * the document, or hidden when it was shown before.
 */
export const suspense = (fallback, content) => ({
  place(c) {
    let s = c.again ? null : c.next;
    while (s && s !== c.end && s.nodeType === 8 && !s.data.startsWith('k:')) s = s.nextSibling;
    let e;
    let server = '';
    if (s && s !== c.end && s.nodeType === 8) {
      e = s.nextSibling;
      while (e && e.data !== '/' + s.data) e = e.nextSibling;
    }
    if (e) {
      server = s.data.endsWith(':fallback') ? 'fallback' : 'content';
      c.next = e.nextSibling;
    } else {
      s = insertAt(c, comment());
      e = insertAt(c, comment());
    }

    let early = [];
    let loads = false;
    let boundary;
    let dead = false;
    let comp;
    let done;
    // The content before it is shown, and its nodes while they are hidden.
    let body;
    const hidden = new Map();
    // The fallback begins at `f`.
    let f;
    let gone;
    const gate = {
      off: false,
      up: krateGetOwner(),
      mounts: [],
      // What is shown stays while a transition waits.
      suspend: (t, kept) => (boundary ? boundary.suspend(t, kept) : early.push(t)),
      // A resource loads in the browser only: the server had no data.
      load: (t) => {
        loads = true;
        gate.suspend(t);
      },
    };
    own(() => {
      dead = true;
      if (gone) gone();
      if (done) done();
    });

    const fill = (at, hydrate) => {
      comp = { kids: [], hooks: [] };
      done = strictly(hydrate, () => part(comp, () => {
        const me = krateGetOwner();
        me.given = { ctx: HERE, get: gate, up: me.given };
        place(content(), at);
      }));
    };
    const cover = (off) => {
      gate.off = off;
      hide(comp, off);
    };
    const wait = (adopt) => {
      const parent = e.parentNode;
      parent.insertBefore((f = comment()), adopt ? s.nextSibling : e);
      const at = { parent, next: f.nextSibling, end: e };
      gone = strictly(false, () => part({ kids: [], hooks: [] }, () => place(fallback(), at)));
      removeRest(at, e);
    };
    const swap = later(() => {
      if (dead || !e.parentNode) return;
      if (boundary.showingContent()) {
        gone();
        gone = null;
        clear(f, e);
        if (body) e.before(body);
        body = null;
        for (const [n, v] of hidden) {
          if (n.nodeType === 3) n.data = v;
          else n.style.setProperty('display', ...v);
        }
        hidden.clear();
        krateRefsCommit();
        cover(false);
        for (const go of gate.mounts.splice(0)) waits.mount(gate.up, go);
      } else {
        cover(true);
        for (let n = s.nextSibling; n !== e; n = n.nextSibling) {
          if (n.nodeType === 1) {
            hidden.set(n, [n.style.display, n.style.getPropertyPriority('display')]);
            n.style.setProperty('display', 'none', 'important');
          } else if (n.nodeType === 3) {
            hidden.set(n, n.data);
            n.data = '';
          }
        }
        wait(false);
      }
    });
    const start = () => {
      const on = !early.length;
      if (!on) {
        cover(true);
        wait(server === 'fallback');
        noteFallbackShown();
      } else if (body) {
        clear(s.nextSibling, e);
        e.before(body);
        body = null;
      }
      boundary = createBoundary('', swap, { anchor: s, initialContent: on });
      for (const t of early) boundary.suspend(t);
      early = null;
    };
    const fragment = () => {
      body = document.createDocumentFragment();
      body.into = e.parentNode.into || e.parentNode;
      return body;
    };
    const adopt = () => {
      const at = { parent: e.parentNode, next: s.nextSibling, end: e };
      try {
        fill(at, true);
      } catch (err) {
        if (!waiting(err)) throw err;
        early = [];
        loads = false;
        err.thenable.then(again, again);
        return;
      }
      removeRest(at, e);
      if (loads) {
        fragment();
        while (s.nextSibling !== e) body.append(s.nextSibling);
      }
      start();
    };
    const again = later(() => {
      if (!dead && e.parentNode) adopt();
    });

    krateRefsBatch(() => {
      if (server === 'content') adopt();
      else {
        fill({ parent: fragment(), next: null }, false);
        start();
      }
    });
  },
});

// A resource that is read while it loads makes the boundary around the read
// wait, else the one around where it was made. This is the name in the copies of
// the runtime's modules: pages with the whole one have another.
globalThis.__cSuspenseHook = {
  current: krateGetOwner,
  suspend: (creator, t) => {
    const b = near(krateGetOwner()) || near(creator);
    if (b && t) b.load(t);
  },
};
