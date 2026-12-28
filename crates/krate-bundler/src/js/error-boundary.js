// error.tsx in the browser ("krate:error-boundary"), only on pages below one.
//
// The server writes the content of a segment between <!--krate:error:N--> and
// <!--/krate:error-->, N being the place of its error.tsx in the page's list
// (outermost first). An error thrown below, while rendering, in an effect or
// in an update, replaces what is between them; the layouts around stay.
//
// The bundler imports the runtime names below from the modules that define
// them: through krate:runtime every page of the site would load them.

import { el } from 'krate:client';
import {
  attachOwner,
  componentOwner,
  createOwner,
  disposeNode,
  krateGetOwner,
  krateHandleError,
  krateMountFields,
  krateMountGate,
  krateRefsBatch,
  krateSetMountGate,
  krateHosted,
  krateSetOwner,
  onCleanup,
  setBoundary,
  unmountOwner,
} from 'krate:runtime';

const OPEN = 'krate:error';
const CLOSE = '/krate:error';
const starts = (n) => !!n && n.nodeType === 8 && n.data.startsWith(OPEN);
const ends = (n) => n.nodeType === 8 && n.data === CLOSE;

// onMount callbacks run after the render, outside any effect.
const gate = krateMountGate();
krateSetMountGate((component, run) =>
  gate(component, () => {
    try {
      run();
    } catch (error) {
      if (!krateHandleError(error, component)) throw error;
    }
  }),
);

/** What the error page gets: always an object with a message and a digest. */
function describe(thrown) {
  const error = Object(thrown) === thrown ? thrown : new Error(String(thrown));
  if (Object.isExtensible(error)) {
    error.message ??= '';
    error.digest ??= '';
  }
  return error;
}

/** `type` with what is thrown below it handed to `caught`. */
function guarded(type, caught) {
  return (props) => {
    const owner = createOwner('error.tsx', componentOwner());
    setBoundary(owner, caught);
    attachOwner(owner);
    onCleanup(() => unmountOwner(owner));
    return el(type, props);
  };
}

/** The end of the range `open` starts. */
function closing(open, end) {
  let depth = 0;
  for (let n = open.nextSibling; n && n !== end; n = n.nextSibling) {
    if (starts(n)) depth++;
    else if (ends(n) && !depth--) return n;
  }
  return null;
}

/** Removes the nodes from `n` up to `end`. */
function clear(n, end) {
  while (n && n !== end) {
    const next = n.nextSibling;
    disposeNode(n);
    n.remove();
    n = next;
  }
}

function under(owner, fn) {
  const previous = krateSetOwner(owner);
  try {
    return fn();
  } finally {
    krateSetOwner(previous);
  }
}

/** Puts a new instance of `node` between the markers, under `owner`. */
function replace(open, close, owner, node) {
  const parent = close.parentNode;
  clear(open.nextSibling, close);
  krateRefsBatch(() => {
    const f = document.createDocumentFragment();
    f.append(under(owner, () => node.mount(parent)));
    krateMountFields(f);
    parent.insertBefore(f, close);
  });
}

/**
 * The boundary of a page that hydrates: `content` gives the element of what
 * is inside the segment, `page` is the error page. One that fails hands its
 * error to the boundary around this one.
 */
export function ErrorBoundary({ page, content }) {
  const owner = krateGetOwner();
  let open;
  let close;
  let failed = false;
  let gone = false;
  onCleanup(() => (gone = true));
  const reset = () => {
    if (!failed || gone) return;
    failed = false;
    show(inside());
  };
  const show = krateHosted((node) => {
    try {
      replace(open, close, owner, node);
    } catch (error) {
      if (!failed) caught(error);
      else if (!krateHandleError(error, owner)) throw error;
    }
  });
  // The content goes once the running render or update is over.
  const caught = (thrown) => {
    // redirect() navigates and throws to stop the render.
    if (failed || thrown?.__krateRedirect) return true;
    failed = true;
    console.error(thrown);
    queueMicrotask(() => {
      if (!gone) show(el(page, { error: describe(thrown), reset, retry: reset }));
    });
    return true;
  };
  const inside = () => el(guarded(content, caught), {});
  return {
    __ka: 1,
    mount(parent) {
      const f = document.createDocumentFragment();
      f.append((open = document.createComment(OPEN)), (close = document.createComment(CLOSE)));
      try {
        close.before(under(owner, () => inside().mount(parent)));
      } catch (error) {
        caught(error);
      }
      return f;
    },
    adopt(c) {
      open = c.next;
      close = starts(open) ? closing(open, c.end) : null;
      if (!close) {
        c.parent.insertBefore(this.mount(c.parent), c.next);
        return;
      }
      const inner = { parent: c.parent, next: open.nextSibling, end: close };
      try {
        under(owner, () => inside().adopt(inner));
      } catch (error) {
        caught(error);
      }
      clear(inner.next, close);
      c.next = close.nextSibling;
    },
  };
}

/** The markers of the innermost segment around a node. */
function around(node) {
  for (let at = node; at; at = at.parentNode) {
    let depth = 0;
    for (let n = at.previousSibling; n; n = n.previousSibling) {
      if (ends(n)) depth++;
      else if (starts(n) && !depth--) return n;
    }
  }
  return null;
}

const failing = new WeakSet();

// Replaces the segment around `node`. Its content came from the server, so
// reset() loads the page again.
function fail(node, pages, thrown) {
  const open = around(node);
  if (!open) return false;
  if (failing.has(open) || thrown?.__krateRedirect) return true;
  const close = closing(open);
  const page = pages[open.data.slice(OPEN.length + 1)];
  if (!close || !page) return false;
  failing.add(open);
  console.error(thrown);
  queueMicrotask(() => {
    if (!open.isConnected) return;
    const reset = () => location.reload();
    const next = (error) => fail(open, pages, error);
    try {
      replace(open, close, null, el(guarded(page, next), { error: describe(thrown), reset, retry: reset }));
    } catch (error) {
      if (!next(error)) throw error;
    }
  });
  return true;
}

/** Hydrates an island of a server page, whose errors go to its segment. */
export function mountIsland(type, host, pages, hydrate) {
  if (!around(host)) return hydrate(type);
  const caught = (error) => fail(host, pages, error);
  try {
    hydrate(guarded(type, caught));
  } catch (error) {
    if (!caught(error)) throw error;
  }
}
