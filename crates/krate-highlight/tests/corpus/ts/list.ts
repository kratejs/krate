/**
 * Keyed list reconciliation for compiled `.map()` lists.
 *
 * Each list item is a "row": a pair of comment markers around the nodes the
 * map callback rendered, plus an ownership root that holds the row's effects
 * and cleanups. When the source array changes, rows are matched by key (the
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
  start: Comment;
  end: Comment;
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

function newRowMarkers(): [Comment, Comment] {
  return [document.createComment(''), document.createComment('')];
}

// Run the row's render inside its own ownership root and register the root's
// disposer on the start marker, so disposeNode(start) unmounts the row.
function renderInRoot(state: ListState, row: Row, item: unknown, i: number, body: (v: unknown) => void): void {
  createRoot((dispose) => {
    trackEffect(row.start, dispose);
    // The row is an effect owner: components it renders are its children, so
    // removing the row unmounts them (React effect cleanups) in one call.
    const listId = (state.start.nodeValue || '').slice(2);
    const { value, owner } = krateWithOwner(() =>
      krateWithIdScope(listId ? listId + ':' + row.key : '', () => {
        if (!state.accessor) return state.render(item, i);
        const [getItem, setItem] = createSignal<unknown>(item);
        const [getIndex, setIndex] = createSignal<number>(i);
        row.setItem = setItem as (v: () => unknown) => void;
        row.setIndex = setIndex;
