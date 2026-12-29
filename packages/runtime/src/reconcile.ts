import { createEffect } from './signal.js';
import { disposeNode } from './dom.js';

/**
 * DOM-level list reconciliation.
 * Diffs old children against new items and mutates the DOM directly:
 * reuses keyed nodes, creates new ones, removes stale ones.
 *
 * @param parent - the parent DOM node
 * @param startMarker - comment boundary marking start of list region
 * @param endMarker - comment boundary marking end of list region
 * @param items - new array of items
 * @param mapFn - creates a DOM node for each item
 * @param keyFn - optional key extractor for keyed reconciliation
 */
export function reconcile<T>(
  parent: Node,
  startMarker: Node,
  endMarker: Node,
  items: T[],
  mapFn: (item: T, index: number) => Node,
  keyFn?: (item: T) => string | number
): void {
  // Collect existing child nodes between startMarker and endMarker
  const existing: Node[] = [];
  let node = startMarker.nextSibling;
  while (node && node !== endMarker) {
    existing.push(node);
    node = node.nextSibling;
  }

  if (keyFn) {
    // Keyed reconciliation: reuse the existing node for a key still present
    // (preserving DOM state such as focus/scroll), create nodes only for new
    // keys, then drop stale nodes and reorder.
    const existingByKey = new Map<string | number, Node>();
    for (const child of existing) {
      const key = (child as any).__k;
      if (key != null && !existingByKey.has(key)) existingByKey.set(key, child);
    }

    const newNodes: Node[] = [];
    for (let i = 0; i < items.length; i++) {
      const key = keyFn(items[i]);
      let node = existingByKey.get(key);
      if (node) {
        // Consume the key so a later duplicate key falls back to a fresh node.
        existingByKey.delete(key);
      } else {
        node = mapFn(items[i], i);
        (node as any).__k = key;
      }
      newNodes.push(node);
    }

    // Remove nodes whose keys are no longer present.
    for (const child of existingByKey.values()) {
      if (child.parentNode === parent) {
        disposeNode(child);
        parent.removeChild(child);
      }
    }

    // Place nodes in order. Newly created nodes (not yet attached) are gathered
    // into consecutive runs and inserted as a single DocumentFragment, so a
    // block of new items costs one DOM mutation instead of one per node. Reused
    // nodes are moved individually only when they are out of position.
    let i = 0;
    while (i < newNodes.length) {
      const prevNode = i === 0 ? startMarker : newNodes[i - 1];
      if (newNodes[i].parentNode !== parent) {
        const frag = document.createDocumentFragment();
        const ref = prevNode.nextSibling;
        do {
          frag.appendChild(newNodes[i]);
          i++;
        } while (i < newNodes.length && newNodes[i].parentNode !== parent);
        parent.insertBefore(frag, ref);
      } else {
        if (newNodes[i] !== prevNode.nextSibling) {
          parent.insertBefore(newNodes[i], prevNode.nextSibling);
        }
        i++;
      }
    }
  } else {
    // Unkeyed: index-based reconciliation. Existing nodes are replaced in
    // place, excess nodes are dropped, and the new tail is appended as a single
    // DocumentFragment insert.
    const existingLen = existing.length;
    const replacementLen = Math.min(existingLen, items.length);

    for (let i = 0; i < replacementLen; i++) {
      const newNode = mapFn(items[i], i);
      if (existing[i] !== newNode) {
        disposeNode(existing[i]);
        parent.replaceChild(newNode, existing[i]);
      }
    }

    for (let i = items.length; i < existingLen; i++) {
      if (existing[i].parentNode === parent) {
        disposeNode(existing[i]);
        parent.removeChild(existing[i]);
      }
    }

    if (items.length > existingLen) {
      const frag = document.createDocumentFragment();
      for (let i = existingLen; i < items.length; i++) {
        frag.appendChild(mapFn(items[i], i));
      }
      parent.insertBefore(frag, endMarker);
    }
  }
}

/**
 * Conditional branch swapping between two comment markers.
 * When the signal changes, tears down the current branch and inserts the new one.
 *
 * @param parent - the parent DOM node
 * @param startMarker - comment boundary marking start of conditional region
 * @param endMarker - comment boundary marking end of conditional region
 * @param test - reactive function returning boolean
 * @param trueContent - function returning DOM node for true branch
 * @param falseContent - function returning DOM node for false branch, or null for empty
 */
export function conditional(
  parent: Node,
  startMarker: Node,
  endMarker: Node,
  test: () => boolean,
  trueContent: () => Node,
  falseContent: (() => Node) | null
): void {
  let current: Node | null = null;

  createEffect(() => {
    const value = test();
    const newNode = value ? trueContent() : (falseContent ? falseContent() : null);

    if (current) {
      if (newNode) {
        disposeNode(current);
        parent.replaceChild(newNode, current);
      } else {
        disposeNode(current);
        parent.removeChild(current);
      }
    } else if (newNode) {
      parent.insertBefore(newNode, endMarker);
    }
    current = newNode;
  });
}

// Tree reconciliation (SPA navigation)
// Diffs a live DOM subtree against a freshly-parsed one, patching only what
// changed. Unchanged nodes are kept in place so their state survives navigation:
// element listeners attached at hydration (`__krate_<event>` props), media
// playback, focus, scroll, CSS animations. Slot markers (`<!--k:id-->`) and
// `data-k` elements act as stable identity anchors between pages.

function nodeKey(n: Node): string | null {
  if (n.nodeType === Node.COMMENT_NODE) {
    const v = n.nodeValue || '';
    if (v.indexOf('k:') === 0) return v;
    return null;
  }
  if (n.nodeType === Node.ELEMENT_NODE) {
    const el = n as Element;
    const dk = el.getAttribute('data-k');
    if (dk) return dk;
    const kc = el.getAttribute('data-kc');
    if (kc) return 'kc:' + kc;
    const id = el.getAttribute('id');
    if (id) return '#' + id;
  }
  return null;
}

function syncAttributes(oldEl: Element, newEl: Element): void {
  const newAttrs = newEl.attributes;
  const oldAttrs = oldEl.attributes;
  const newLen = newAttrs.length;
  const oldLen = oldAttrs.length;
  if (newLen === 0 && oldLen === 0) return;
  // Pass 1: apply (or update) attributes present on the new element.
  for (let i = 0; i < newLen; i++) {
    const attr = newAttrs[i];
    if (oldEl.getAttribute(attr.name) !== attr.value) {
      oldEl.setAttribute(attr.name, attr.value);
    }
  }
  // Pass 2: remove attributes no longer present. Iterate backwards because
  // removing an attribute shifts the live NamedNodeMap left.
  for (let i = oldEl.attributes.length - 1; i >= 0; i--) {
    const name = oldEl.attributes[i].name;
    if (!newEl.hasAttribute(name)) {
      oldEl.removeAttribute(name);
    }
  }
}

function replaceNode(oldNode: Node, newNode: Node): Node {
  const imported = document.importNode(newNode, true);
  if (oldNode.parentNode) {
    disposeNode(oldNode);
    oldNode.parentNode.replaceChild(imported, oldNode);
    return imported;
  }
  return imported;
}

function compatible(oldNode: Node, newNode: Node): boolean {
  if (oldNode.nodeType !== newNode.nodeType) return false;
  if (oldNode.nodeType === Node.ELEMENT_NODE) {
    return (oldNode as Element).tagName === (newNode as Element).tagName;
  }
  return true;
}

function reconcileNode(oldNode: Node, newNode: Node): Node {
  if (!compatible(oldNode, newNode)) return replaceNode(oldNode, newNode);

  if (oldNode.nodeType === Node.TEXT_NODE) {
    if (oldNode.nodeValue !== newNode.nodeValue) oldNode.nodeValue = newNode.nodeValue;
    return oldNode;
  }
  if (oldNode.nodeType === Node.COMMENT_NODE) {
    if (oldNode.nodeValue !== newNode.nodeValue) return replaceNode(oldNode, newNode);
    return oldNode;
  }
  if (oldNode.nodeType !== Node.ELEMENT_NODE) return oldNode;

  const oldEl = oldNode as Element;
  const newEl = newNode as Element;
  if (nodeKey(oldEl) !== nodeKey(newEl)) return replaceNode(oldEl, newEl);
  // A <template>'s content is not in childNodes, so it cannot be diffed in
  // place; replace it whenever its markup changed (conditional branches are
  // carried in <template data-kc> elements).
  if (oldEl.tagName === 'TEMPLATE') {
    if ((oldEl as HTMLTemplateElement).innerHTML !== (newEl as HTMLTemplateElement).innerHTML) {
      return replaceNode(oldEl, newEl);
    }
    syncAttributes(oldEl, newEl);
    return oldEl;
  }

  syncAttributes(oldEl, newEl);
  reconcileChildren(oldEl, newEl);
  return oldEl;
}

function reconcileChildren(parent: Node, newParent: Node): void {
  const oldNodes = parent.childNodes;
  const newNodes = newParent.childNodes;
  const oldLen = oldNodes.length;
  const newLen = newNodes.length;
  if (oldLen === 0 && newLen === 0) return;

  // Fast path: identical child counts and identical node keys in order. This
  // is the common case for static navigation, and it avoids building the
  // key maps, child arrays, and per-node bookkeeping entirely.
  if (oldLen === newLen) {
    let same = true;
    for (let i = 0; i < newLen; i++) {
      if (nodeKey(oldNodes[i]) !== nodeKey(newNodes[i])) {
        same = false;
        break;
      }
    }
    if (same) {
      for (let i = 0; i < newLen; i++) {
        reconcileNode(oldNodes[i], newNodes[i]);
      }
      return;
    }
  }

  const oldKids = Array.from(oldNodes);
  const newKids = Array.from(newNodes);

  const keyToIndex = new Map<string, number>();
  const unkeyedOld: number[] = [];
  oldKids.forEach((c, i) => {
    const k = nodeKey(c);
    if (k != null) {
      if (!keyToIndex.has(k)) keyToIndex.set(k, i);
    } else {
      unkeyedOld.push(i);
    }
  });

  const consumed = new Set<number>();
  let lastPlacedIndex = 0;
  let anchor: Node | null = null;
  let unkeyedPtr = 0;

  const nextUnkeyed = (): number => {
    while (unkeyedPtr < unkeyedOld.length && consumed.has(unkeyedOld[unkeyedPtr])) unkeyedPtr++;
    return unkeyedPtr < unkeyedOld.length ? unkeyedOld[unkeyedPtr] : -1;
  };

  for (const newChild of newKids) {
    const k = nodeKey(newChild);
    let placedNode: Node;

    if (k != null && keyToIndex.has(k)) {
      const idx = keyToIndex.get(k)!;
      keyToIndex.delete(k);
      consumed.add(idx);
      const oldChild = oldKids[idx];
      if (idx < lastPlacedIndex) {
        parent.insertBefore(oldChild, anchor);
      } else {
        lastPlacedIndex = idx;
      }
      placedNode = reconcileNode(oldChild, newChild);
    } else if (k == null) {
      const candIdx = nextUnkeyed();
      if (candIdx >= 0 && compatible(oldKids[candIdx], newChild)) {
        consumed.add(candIdx);
        const oldChild = oldKids[candIdx];
        if (oldChild.parentNode === parent && oldChild.nextSibling !== anchor) {
          parent.insertBefore(oldChild, anchor);
        }
        placedNode = reconcileNode(oldChild, newChild);
      } else {
        placedNode = document.importNode(newChild, true);
        parent.insertBefore(placedNode, anchor);
      }
    } else {
      // Keyed but not present in old tree -> insert new
      placedNode = document.importNode(newChild, true);
      parent.insertBefore(placedNode, anchor);
    }
    anchor = placedNode.nextSibling;
  }

  oldKids.forEach((c, i) => {
    if (!consumed.has(i) && c.parentNode === parent) {
      disposeNode(c);
      parent.removeChild(c);
    }
  });
}

/**
 * Reconciles a live DOM subtree against freshly-parsed markup.
 * Keeps unchanged nodes (and their state), patches attributes/text, and only
 * inserts/replaces/removes nodes that actually differ. Used by the SPA router
 * on navigation so persistent components don't get destroyed and re-created.
 *
 * @param oldRoot - the live element currently in the document
 * @param newRoot - the parsed element from the navigated-to page
 */
export function reconcileTrees(oldRoot: Node, newRoot: Node): void {
  if (oldRoot.nodeType !== Node.ELEMENT_NODE || newRoot.nodeType !== Node.ELEMENT_NODE) {
    return;
  }
  const oldEl = oldRoot as Element;
  const newEl = newRoot as Element;
  if (oldEl.tagName !== newEl.tagName) {
    const imported = document.importNode(newRoot, true);
    if (oldEl.parentNode) {
      disposeNode(oldEl);
      oldEl.parentNode.replaceChild(imported, oldEl);
    }
    return;
  }
  syncAttributes(oldEl, newEl);
  reconcileChildren(oldEl, newEl);
}
