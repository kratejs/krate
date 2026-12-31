/**
 * Keyed list reconciliation for compiled `.map()` lists.
 *
 * Each list item is a "row": the nodes the map callback rendered between a
 * pair of comment markers, plus an ownership root that holds the row's effects
 * and cleanups. A row that is one element needs no markers: the element is
 * both its start and its end. When the source array changes, rows are matched by key (the
 * `key` prop of the element the callback returns, compared as a string like
 * React; items without a key use their index). Matching rows keep their DOM
 * nodes, component state, effects and refs; only rows whose key disappeared
 * are disposed, only new keys render, and rows are moved with the minimum
 * number of DOM moves (rows on the longest increasing subsequence of old
 * positions stay put).
 *
 * In accessor mode the callback receives `item()` / `index()` getters backed
 * by per-row signals, so a new item object for an existing key updates the
 * row in place and the index updates after a move. In value mode (callbacks
 * the compiler cannot rewrite, such as `.map(renderRow)` or destructured
 * parameters) the callback receives plain values and a row whose item changed
 * is re-rendered.
 *
 * On hydration the server-rendered rows (`<!--k:ID:KEY-->...<!--/k:ID:KEY-->`)
 * are adopted by key: the callback runs in virtual-node mode and its output is
 * bound to the existing DOM instead of replacing it.
 */
import { createEffect, createRoot, createSignal, onCleanup, untrack } from './signal.js';
import { krateUnmount, krateWithOwner } from './effects.js';
import {
  adoptValue,
  appendChild,
  disposeNode,
  insertAt,
  krateHasExitHook,
  krateRemoveNode,
  removeRest,
  trackEffect,
  withDOM,
  withVNodes,
  type AdoptCursor,
  type KrateAdoptable,
} from './dom.js';
import { krateMuteEvents } from './events.js';
import { krateWithIdScope } from './use-id.js';

export type KeyFn = ((item: unknown, index: number) => unknown) | null;
export type RenderFn = (item: unknown, index: unknown) => unknown;

interface Row {
  key: string;
  item: unknown;
  index: number;
  /** The first and last node: markers, or the one element. Null until a new row has rendered. */
  start: Node;
  end: Node;
  setItem: ((v: () => unknown) => void) | null;
  setIndex: ((v: number) => void) | null;
  /** False for a server-rendered row that has not been adopted yet. */
  live: boolean;
}

interface ListState {
  start: Comment;
  end: Comment;
  rows: Row[];
  keyFn: KeyFn;
  render: RenderFn;
  accessor: boolean;
  usesIndex: boolean;
}

/** Canonical key: explicit keys are `$` + String(key); implicit keys are the index. */
function keyOf(keyFn: KeyFn, item: unknown, i: number): string {
  if (!keyFn) return String(i);
  const k = keyFn(item, i);
  if (k == null) return String(i);
  if (typeof k === 'object' || typeof k === 'function') return objectKey(k as object);
  return '$' + String(k);
}

// Object keys (a DOM node, say) have no useful string form, so they are keyed
// by identity: a stable id per object.
let objectIds: WeakMap<object, number> | undefined;
let nextObjectId = 0;
let warnedObjectKey = false;

function objectKey(k: object): string {
  const ids = objectIds || (objectIds = new WeakMap());
  let id = ids.get(k);
  if (id === undefined) {
    id = ++nextObjectId;
    ids.set(k, id);
  }
  if (!warnedObjectKey) {
    warnedObjectKey = true;
    console.error(
      'A list key is a DOM node or object. Use a string or number as the key; Krate keys the row by object identity instead.',
    );
  }
  return '@o' + id;
}

function decodeKey(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

function warnDuplicates(dups: string[]): void {
  const shown = dups.map((k) => (k.charAt(0) === '$' ? k.slice(1) : k));
  console.error(
    'Encountered two children with the same key, `' +
      shown.join('`, `') +
      '`. Keys should be unique so that components maintain their identity across updates. ' +
      'Krate keeps the first occurrence on its existing row and renders each duplicate as its own row.',
  );
}

// Runs the row's render inside its own ownership root and registers the root's
// disposer on the row's start, so disposeNode(start) unmounts the row. A row
// with no start gets it from `body`; if the row fails before, its root ends.
function renderInRoot(state: ListState, row: Row, item: unknown, i: number, body: (v: unknown) => void): void {
  createRoot((dispose) => {
    const early = row.start;
    if (early) trackEffect(early, dispose);
    try {
      // The row is an effect owner: components it renders are its children, so
      // removing the row unmounts them (React effect cleanups) in one call.
      const listId = (state.start.nodeValue || '').slice(2);
      const { value, owner } = krateWithOwner(() =>
        krateWithIdScope(listId ? listId + ':' + row.key : '', () => {
          if (!state.accessor) return state.render(item, i);
          const [getItem, setItem] = createSignal<unknown>(item);
          row.setItem = setItem as (v: () => unknown) => void;
          if (!state.usesIndex) return state.render(getItem, () => row.index);
          const [getIndex, setIndex] = createSignal<number>(i);
          row.setIndex = setIndex;
          return state.render(getItem, getIndex);
        }),
      );
      onCleanup(() => krateUnmount(owner));
      body(value);
    } catch (err) {
      if (!early) dispose();
      throw err;
    }
    if (!early) trackEffect(row.start, dispose);
  });
}

// Gives a row that has rendered between `prev` and `next` its first and last
// node. An element stays in its place for as long as the row, unlike a text or
// the nodes of a region; one that may stay behind for its exit does not.
function bound(row: Row, parent: Node, prev: Node | null, next: Node | null, one = !krateHasExitHook()): void {
  const first = prev ? prev.nextSibling : parent.firstChild;
  if (one && first && first !== next && first.nodeType === 1 && first.nextSibling === next) {
    (first as { __kr?: 1 }).__kr = 1;
    row.start = row.end = first;
  } else {
    row.start = parent.insertBefore(document.createComment(''), first);
    row.end = parent.insertBefore(document.createComment(''), next);
  }
}

type RowFragment = DocumentFragment & { __row: Row };

function createRow(state: ListState, key: string, item: unknown, i: number): RowFragment {
  const none = null as unknown as Node;
  const row: Row = { key, item, index: i, start: none, end: none, setItem: null, setIndex: null, live: true };
  const frag = document.createDocumentFragment() as RowFragment;
  withDOM(() =>
    renderInRoot(state, row, item, i, (v) => {
      // An element that is in another row already is moved here: rows that
      // share one have markers.
      const shared = v instanceof Node && v.parentNode;
      appendChild(frag, v);
      bound(row, frag, null, null, shared ? false : undefined);
    }),
  );
  frag.__row = row;
  return frag;
}

// Adopt a server-rendered row: render in virtual-node mode and bind the result
// to the nodes between its markers, or to its one element. If adoption throws
// (a component that manipulates its own output imperatively, for example), the
// row is rendered fresh in place.
function adoptRow(state: ListState, row: Row, item: unknown, i: number): void {
  row.item = item;
  row.index = i;
  row.live = true;
  const { start, end } = row;
  const parent = start.parentNode as Node;
  // The markers of the list are around its rows.
  const prev = start.previousSibling as Node;
  const next = end.nextSibling;
  const one = start === end;
  if (one) row.start = row.end = null as unknown as Node;
  try {
    withVNodes(() =>
      renderInRoot(state, row, item, i, (v) => {
        const c: AdoptCursor = { parent, next: one ? start : start.nextSibling, end: one ? next : end };
        withDOM(() => adoptValue(v, c));
        removeRest(c, c.end as Node | null);
        if (one) bound(row, parent, prev, next);
      }),
    );
  } catch (err) {
    console.error(err);
    removeRest({ parent, next: prev.nextSibling }, next);
    const frag = createRow(state, row.key, item, i);
    Object.assign(row, frag.__row);
    parent.insertBefore(frag, next);
  }
}

/** Disposes and removes a row's nodes, markers included. */
function removeRow(row: Row): void {
  const { start, end } = row;
  const parent = start.parentNode;
  if (!parent) return;
  // A removed row's element may stay for its exit animation (see krateSetExitHook).
  if (start === end) {
    krateRemoveNode(parent, start);
    return;
  }
  let n = start.nextSibling;
  while (n && n !== end) {
    const next = n.nextSibling;
    krateRemoveNode(parent, n);
    n = next;
  }
  disposeNode(start);
  parent.removeChild(start);
  if (end.parentNode === parent) parent.removeChild(end);
}

/** Move a row's nodes (markers included) before `ref`. */
function moveRow(row: Row, ref: Node): void {
  const parent = ref.parentNode as Node;
  if (row.end.nextSibling === ref) return;
  let n: Node | null = row.start;
  while (n) {
    const next: Node | null = n === row.end ? null : n.nextSibling;
    parent.insertBefore(n, ref);
    n = next;
  }
}

/**
 * Indices (into `seq`) of a longest strictly increasing subsequence of the
 * non-negative entries. O(n log n).
 */
export function longestIncreasingSubsequence(seq: ArrayLike<number>): number[] {
  const n = seq.length;
  const prev = new Int32Array(n);
  const tails: number[] = [];
  for (let i = 0; i < n; i++) {
    const v = seq[i];
    if (v < 0) continue;
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (seq[tails[mid]] < v) lo = mid + 1;
      else hi = mid;
    }
    prev[i] = lo > 0 ? tails[lo - 1] : -1;
    tails[lo] = i;
  }
  const out = new Array<number>(tails.length);
  let k = tails.length ? tails[tails.length - 1] : -1;
  for (let j = tails.length - 1; j >= 0; j--) {
    out[j] = k;
    k = prev[k];
  }
  return out;
}

function toArray(raw: unknown): unknown[] {
  if (raw == null) return [];
  if (Array.isArray(raw)) return raw;
  if (typeof (raw as { [Symbol.iterator]?: unknown })[Symbol.iterator] === 'function') {
    return Array.from(raw as Iterable<unknown>);
  }
  return [];
}

// Focus and selection survive row moves: a browser blurs an element that is
// detached even momentarily, so the active element is restored after the
// update when it is still in the document (React does the same on commit).
function captureFocus(scope: Node | null): (() => void) | null {
  if (typeof document === 'undefined') return null;
  const active = document.activeElement as HTMLElement | null;
  if (!active || active === document.body || !scope || !scope.contains(active)) return null;
  let sel: [number | null, number | null, string | null] | null = null;
  try {
    const input = active as HTMLInputElement;
    if (typeof input.selectionStart === 'number') {
      sel = [input.selectionStart, input.selectionEnd, input.selectionDirection];
    }
  } catch {
    sel = null;
  }
  return () => {
    if (document.activeElement === active || !active.isConnected) return;
    active.focus({ preventScroll: true });
    if (sel) {
      try {
        (active as HTMLInputElement).setSelectionRange(sel[0], sel[1], (sel[2] || undefined) as 'forward' | 'backward' | 'none' | undefined);
      } catch {
        // Not every input type supports selection ranges.
      }
    }
  };
}

function updateItem(row: Row, item: unknown): void {
  if (row.item !== item) {
    row.item = item;
    if (row.setItem) row.setItem(() => item);
  }
}

function update(state: ListState, items: unknown[]): void {
  const { end, keyFn } = state;
  const parent = end.parentNode as Node;
  const oldRows = state.rows;
  const n = items.length;

  // Match the entire live sequence before changing any signals. A duplicate
  // has a synthetic key that keyOf cannot produce, so it still goes through
  // the normal warning and matching path. Evaluate each key exactly once.
  const keys = new Array<string>(n);
  let stable = n === oldRows.length;
  for (let i = 0; i < n; i++) {
    const k = keys[i] = keyOf(keyFn, items[i], i);
    if (stable) {
      const row = oldRows[i];
      stable = row.live && row.key === k && (state.accessor || row.item === items[i]);
    }
  }
  if (stable) {
    if (state.accessor) {
      for (let i = 0; i < n; i++) updateItem(oldRows[i], items[i]);
    }
    return;
  }

  // Index the next rows once. Duplicate occurrences have their own
  // namespace, disjoint from explicit, positional and object keys.
  const positions = new Map<string, number>();
  let duplicates: Map<string, number> | undefined;
  const warnings: string[] = [];
  for (let i = 0; i < n; i++) {
    const k = keys[i];
    if (positions.has(k)) {
      warnings.push(k);
      duplicates ??= new Map();
      const count = (duplicates.get(k) ?? 0) + 1;
      duplicates.set(k, count);
      keys[i] = '!' + count + ':' + k;
    }
    positions.set(keys[i], i);
  }
  if (warnings.length) warnDuplicates(warnings);

  // Server-rendered rows whose key no new item wants are adopted by position,
  // so a key the build could not compute still hydrates without re-rendering.
  if (oldRows.length && !oldRows[0].live) {
    const serverKeys = new Set(oldRows.map((row) => row.key));
    for (let i = 0; i < n && i < oldRows.length; i++) {
      const row = oldRows[i];
      if (!positions.has(row.key) && !serverKeys.has(keys[i])) row.key = keys[i];
    }
  }

  const restoreFocus = captureFocus(parent);
  const next = new Array<Row | null>(n);
  const sources = new Int32Array(n).fill(-1);
  const kept = new Uint8Array(oldRows.length);
  for (let oi = 0; oi < oldRows.length; oi++) {
    const row = oldRows[oi];
    const i = positions.get(row.key);
    if (i === undefined) continue;
    const item = items[i];
    if (row.live && !state.accessor && (row.item !== item || (state.usesIndex && row.index !== i))) {
      // Value mode cannot update a row in place: re-render it.
      continue;
    }
    kept[oi] = 1;
    sources[i] = oi;
    next[i] = row;
  }

  // Unmount removed rows first, so their cleanups run before new rows mount.
  // A browser blurs a focused node it removes; React's commit hides that from
  // handlers, and so does this.
  krateMuteEvents(() => {
    for (let i = 0; i < oldRows.length; i++) {
      if (!kept[i]) removeRow(oldRows[i]);
    }
  });

  // Update or adopt the rows that stay.
  for (let i = 0; i < n; i++) {
    const row = next[i];
    if (!row) continue;
    const item = items[i];
    if (!row.live) {
      adoptRow(state, row, item, i);
      continue;
    }
    updateItem(row, item);
    if (row.index !== i) {
      row.index = i;
      if (row.setIndex) row.setIndex(i);
    }
  }

  // Render new rows in order (so mount effects run in order). Consecutive new
  // rows share one fragment and are inserted with a single DOM operation.
  const runs = new Array<DocumentFragment | null>(n);
  let run: DocumentFragment | null = null;
  for (let i = 0; i < n; i++) {
    if (next[i]) {
      run = null;
      continue;
    }
    const frag = createRow(state, keys[i], items[i], i);
    next[i] = frag.__row;
    if (run) {
      run.appendChild(frag);
      runs[i - 1] = null;
    } else {
      run = frag;
    }
    runs[i] = run;
  }

  // Place rows from the end, keeping the longest run of rows already in order.
  const stay = new Uint8Array(n);
  for (const i of longestIncreasingSubsequence(sources)) stay[i] = 1;
  // The blur and focus a move causes are not user events (see above).
  krateMuteEvents(() => {
    let anchor: Node = end;
    for (let i = n - 1; i >= 0; i--) {
      const row = next[i] as Row;
      const pending = runs[i];
      if (pending) {
        parent.insertBefore(pending, anchor);
      } else if (sources[i] >= 0 && !stay[i]) {
        moveRow(row, anchor);
      }
      anchor = row.start;
    }
    state.rows = next as Row[];
    if (restoreFocus) restoreFocus();
  });
}

// Collect the server-rendered rows between the list markers. Anything else
// between the markers (stray text, unexpected nodes) is removed.
function collectServerRows(state: ListState, items: unknown[]): void {
  const { start, end } = state;
  const parent = start.parentNode as Node;
  const id = (start.nodeValue || '').slice(2);
  // `<!--k:ID;1-->`: every row is one element and carries no markers of its
  // own. The rows are the server's render of these items, so they take the
  // items' keys in order.
  if (id.endsWith(';1')) {
    const nodes: Node[] = [];
    for (let c: Node | null = start.nextSibling; c && c !== end; c = c.nextSibling) nodes.push(c);
    if (nodes.length === items.length && nodes.every((c) => c.nodeType === 1)) {
      const seen = new Map<string, number>();
      state.rows = nodes.map((node, i) => {
        let key = keyOf(state.keyFn, items[i], i);
        const count = seen.get(key);
        seen.set(key, (count ?? 0) + 1);
        if (count !== undefined) key = '!' + count + ':' + key;
        return { key, item: undefined, index: i, start: node, end: node, setItem: null, setIndex: null, live: false };
      });
      return;
    }
  }
  const prefix = 'k:' + id + ':';
  const rows: Row[] = [];
  let n: Node | null = start.nextSibling;
  while (n && n !== end) {
    const v = n.nodeType === 8 ? n.nodeValue || '' : '';
    if (id && v.indexOf(prefix) === 0) {
      const closeValue = '/' + v;
      let m: Node | null = n.nextSibling;
      while (m && m !== end && !(m.nodeType === 8 && m.nodeValue === closeValue)) m = m.nextSibling;
      if (m && m !== end) {
        rows.push({
          key: decodeKey(v.slice(prefix.length)),
          item: undefined,
          index: rows.length,
          start: n,
          end: m,
          setItem: null,
          setIndex: null,
          live: false,
        });
        n = m.nextSibling;
        continue;
      }
    }
    const nextNode: Node | null = n.nextSibling;
    disposeNode(n);
    parent.removeChild(n);
    n = nextNode;
  }
  // Duplicate server keys: keep the first, drop the rest.
  const seen = new Set<string>();
  state.rows = rows.filter((r) => {
    if (seen.has(r.key)) {
      removeRow(r);
      return false;
    }
    seen.add(r.key);
    return true;
  });
}

function run(state: ListState, getItems: () => unknown, adopt: boolean): void {
  let first = true;
  const dispose = createEffect(() => {
    const items = toArray(getItems());
    untrack(() => {
      if (first) {
        first = false;
        if (adopt) collectServerRows(state, items);
      }
      update(state, items);
    });
  });
  trackEffect(state.start, dispose);
}

function newState(start: Comment, end: Comment, keyFn: KeyFn, render: RenderFn, mode: number): ListState {
  return {
    start,
    end,
    rows: [],
    keyFn,
    render,
    accessor: mode === 1,
    // Rows with getters: only a callback of one parameter never asks for it.
    usesIndex: mode === 1 ? render.length !== 1 : render.length > 1,
  };
}

/**
 * Bind a server-rendered list: `start` is its `<!--k:ID-->` marker. Rows are
 * adopted by key and then reconciled whenever `getItems` changes.
 */
export function krateBindList(start: Comment, getItems: () => unknown, keyFn: KeyFn, render: RenderFn, mode: number): void {
  const closeValue = '/' + (start.nodeValue || '');
  let end: Node | null = start.nextSibling;
  while (end && !(end.nodeType === 8 && end.nodeValue === closeValue)) end = end.nextSibling;
  if (!end) {
    end = document.createComment(closeValue);
    start.parentNode!.insertBefore(end, start.nextSibling);
  }
  run(newState(start, end as Comment, keyFn, render, mode), getItems, true);
}

/**
 * A list nested in rendered JSX (a `.map()` inside a row or component). It
 * mounts as a fragment with its own markers, or adopts a server-rendered list
 * at the hydration cursor.
 */
/**
 * The value krateList returns. Besides mounting itself as DOM it carries its
 * arguments, so a custom renderer (a renderer component's children) can
 * reconcile the list itself.
 */
export interface KrateListValue extends KrateAdoptable {
  items: () => unknown;
  key: KeyFn;
  render: RenderFn;
  mode: number;
}

export function krateList(getItems: () => unknown, keyFn: KeyFn, render: RenderFn, mode: number): KrateListValue {
  return {
    __ka: 1,
    items: getItems,
    key: keyFn,
    render,
    mode,
    mount(): Node {
      const frag = document.createDocumentFragment();
      const start = document.createComment('');
      const end = document.createComment('');
      frag.appendChild(start);
      frag.appendChild(end);
      run(newState(start, end, keyFn, render, mode), getItems, false);
      return frag;
    },
    adopt(c: AdoptCursor): void {
      // A server-rendered list is a `<!--k:ID-->` ... `<!--/k:ID-->` pair at
      // the cursor (closing markers of preceding slots are skipped).
      let n = c.next;
      while (n && n !== c.end && n.nodeType === 8 && (n.nodeValue || '').indexOf('/k:') === 0) n = n.nextSibling;
      if (n && n !== c.end && n.nodeType === 8 && (n.nodeValue || '').indexOf('k:') === 0) {
        const closeValue = '/' + n.nodeValue;
        let m: Node | null = n.nextSibling;
        while (m && m !== c.end && !(m.nodeType === 8 && m.nodeValue === closeValue)) m = m.nextSibling;
        if (m && m !== c.end) {
          c.next = m.nextSibling;
          withDOM(() => run(newState(n as Comment, m as Comment, keyFn, render, mode), getItems, true));
          return;
        }
      }
      insertAt(c, withDOM(() => this.mount()));
    },
  };
}
