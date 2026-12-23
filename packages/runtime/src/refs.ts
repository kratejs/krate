/**
 * React ref semantics for elements and imperative handles.
 *
 * - Object refs get `current = node` on attach and `current = null` on detach.
 * - Callback refs are called with the node on attach. On detach, a React 19
 *   cleanup function returned by the callback is called instead; otherwise the
 *   callback is called with null.
 * - A ref that is neither (a plain variable target) uses the `assign` setter.
 *
 * Every attached element ref is registered so a conditional branch swapped out
 * of the document detaches its refs and swapping it back re-attaches them
 * (krateRefsLeave / krateRefsEnter). Refs are called untracked, so a callback
 * reading signals never subscribes the surrounding effect.
 *
 * An attached callback ref is a scope: effects and cleanups it creates run
 * under the element's component and are disposed when the ref detaches.
 *
 * Elements built by h() attach their refs after their children exist. Inside
 * krateRefsBatch they attach once the batch ends and the element is in the
 * document, in creation order (children before parents), as React attaches
 * refs in the commit.
 */
import { createRoot, currentBoundaryOwner, krateGetOwner, krateHosted, krateSetOwner, routeOwnerError, untrack } from './signal.js';

export type KrateRef = ((value: unknown) => unknown) | { current: unknown } | null | undefined;

interface RefEntry {
  el: unknown;
  ref: KrateRef;
  assign?: (v: unknown) => void;
  on: boolean;
  undo: (() => void) | null;
  /** Component owner current when the ref was registered. */
  owner: unknown;
  boundaryOwner: unknown;
  /** Runs the attach as code of the effect that rendered the element. */
  hosted: (fn: () => void) => void;
}

const run = (fn: () => void): void => fn();

const live = new Set<RefEntry>();

// Calls the ref in its own root: reads are untracked, and effects it creates
// live until the detach.
function attach(e: RefEntry): void {
  if (e.on) return;
  e.on = true;
  const r = e.ref;
  const prev = krateSetOwner(null);
  try {
    e.hosted(() => createRoot((dispose) => {
      krateSetOwner(e.owner);
      let undo: (() => void) | null = null;
      try {
        if (typeof r === 'function') {
          const ret = r(e.el);
          undo = typeof ret === 'function' ? (ret as () => void) : () => r(null);
        } else if (r && typeof r === 'object') {
          r.current = e.el;
          undo = () => {
            r.current = null;
          };
        } else if (e.assign) {
          const set = e.assign;
          set(e.el);
          undo = () => set(null);
        }
      } catch (err) {
        dispose();
        throw err;
      }
      e.undo = () => {
        try {
          if (undo) untrack(undo);
        } finally {
          dispose();
        }
      };
    }));
  } finally {
    krateSetOwner(prev);
  }
}

function detach(e: RefEntry): void {
  if (!e.on) return;
  e.on = false;
  const undo = e.undo;
  e.undo = null;
  if (undo) undo();
}

/**
 * Attaches `value` (an element or an imperative handle) to `ref` and returns
 * the detach function. Used by useImperativeHandle.
 */
export function krateSetRef(ref: KrateRef, value: unknown): () => void {
  const e: RefEntry = { el: value, ref, on: false, undo: null, owner: krateGetOwner(), boundaryOwner: currentBoundaryOwner(), hosted: krateHosted(run) };
  attach(e);
  return () => detach(e);
}

// Refs registered inside krateRefsBatch, waiting for the commit.
let batchDepth = 0;
let queued: RefEntry[] = [];
let retryQueued = false;

/**
 * Runs fn as one commit for element refs: refs that elements built or adopted
 * by h() register meanwhile attach when fn returns, in registration order
 * (children before parents), once their element is in the document. A ref
 * whose element is not in the document yet attaches at a later commit
 * (krateRefsCommit) or in a microtask, whichever finds it connected first.
 */
export function krateRefsBatch<T>(fn: () => T): T {
  batchDepth++;
  try {
    return fn();
  } finally {
    if (--batchDepth === 0) krateRefsCommit();
  }
}

/** Attaches the batched refs whose element is now in the document. */
export function krateRefsCommit(): void {
  if (batchDepth > 0) return;
  const list = queued;
  queued = [];
  commitRefs(list, true);
}

function commitRefs(list: RefEntry[], retryDetached: boolean): void {
  let failed = false;
  let first: unknown;
  for (const e of list) {
    if (!live.has(e)) continue;
    if (!(e.el as Node).isConnected) {
      if (retryDetached) queued.push(e);
      continue;
    }
    try {
      attach(e);
    } catch (err) {
      let error = err;
      try {
        if (routeOwnerError(e, err)) continue;
      } catch (boundaryError) {
        error = boundaryError;
      }
      if (!failed) first = error;
      failed = true;
    }
  }
  if (failed) throw first;
}

function enqueue(e: RefEntry): void {
  queued.push(e);
  if (retryQueued) return;
  retryQueued = true;
  queueMicrotask(() => {
    retryQueued = false;
    krateRefsCommit();
  });
}

// Hydration refs waiting for krateRefsFlush; null when no hydration script is
// holding them.
let deferred: RefEntry[] | null = null;

/**
 * Starts holding hydration refs (called at the start of a page's hydration
 * script) until krateRefsFlush. Components mounted later attach at once.
 */
export function krateRefsHold(): void {
  if (deferred) return;
  deferred = [];
  // Safety net if the script stops before its flush.
  queueMicrotask(krateRefsFlush);
}

/**
 * Attaches the hydration refs queued so far whose element is in the
 * document. The hydration script calls it after every component has bound its
 * DOM (and before the effect commit), so a ref on server-rendered content that
 * a binding replaced (a re-rendered list) is never attached, as in React.
 */
export function krateRefsFlush(): void {
  const list = deferred;
  deferred = null;
  if (!list) return;
  commitRefs(list, false);
}

/**
 * Registers an element ref. mode 'now' attaches immediately (a node built by
 * h() that is about to be inserted), or at the end of the current
 * krateRefsBatch; 'defer' queues it for krateRefsFlush while a hydration
 * script holds refs (krateRefsHold); otherwise it attaches when the element
 * is in the document. A ref on a detached node waits until a conditional
 * branch holding it is shown. Returns the release function (detach plus
 * unregister), safe to call more than once.
 */
export function krateAttachRef(el: Element, ref: KrateRef, assign?: (v: unknown) => void, mode?: 'now' | 'defer'): () => void {
  const e: RefEntry = { el, ref, assign, on: false, undo: null, owner: krateGetOwner(), boundaryOwner: currentBoundaryOwner(), hosted: krateHosted(run) };
  live.add(e);
  if (mode === 'defer' && deferred) {
    deferred.push(e);
  } else if (mode === 'now' && batchDepth > 0) {
    enqueue(e);
  } else if (mode === 'now' || el.isConnected) {
    attach(e);
  }
  return () => {
    live.delete(e);
    detach(e);
  };
}

/** Detaches refs of registered elements inside `root` (a branch leaving the document). */
export function krateRefsLeave(root: Node): void {
  for (const e of live) {
    if (e.on && root.contains(e.el as Node)) detach(e);
  }
}

/** Attaches registered refs whose element is now in the document. */
export function krateRefsEnter(): void {
  for (const e of live) {
    if (!e.on && (e.el as Node).isConnected) attach(e);
  }
}
