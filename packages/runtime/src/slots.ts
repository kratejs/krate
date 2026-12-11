// Hydration helpers for compiler-emitted slot markers.
//
// Conditionals are emitted as comment markers around the active branch only:
//
//   <!--k:ID-->active branch<!--/k:ID-->
//
// with the inactive branch in a hoisted `<template data-kc="ID" data-kb="c|a">`
// (data-kb names the branch the template holds: c = consequent, a = alternate).
// The hydration bootstrap binds nodes inside template content too, so swapping
// moves the very nodes that were bound: handlers and nested bindings of both
// branches keep working across toggles.

import { krateRefsEnter, krateRefsLeave } from './refs.js';
import { krateMountFields } from './events.js';
import { krateKeepForExit, krateRestoreKept } from './dom.js';
import { kratePortalsEnter, kratePortalsIn, kratePortalsLeave } from './portal.js';

export * from './portal.js';

interface CondState {
  /** Branch currently between the markers: 'c' or 'a'. */
  shown: 'c' | 'a';
  /** Detached nodes of the other branch; null while still in the template. */
  other: DocumentFragment | null;
  tpl: HTMLTemplateElement | null;
  end: Comment | null;
}

type CondStart = Comment & { __krateCond?: CondState };

// Branches swapped out of the document. Hydration lookups (findSlot) search
// them too, so a binding registered after a swap still finds its node.
const detached = new Set<DocumentFragment>();
// Start marker of the conditional each detached fragment belongs to.
const detachedStart = new WeakMap<DocumentFragment, Comment>();

/** Fragments holding currently hidden conditional branches. */
export function krateCondDetached(): DocumentFragment[] {
  return Array.from(detached);
}

/**
 * Forgets hidden branches of the previous page (called on slot rescans).
 * Branches whose conditional is still in the document (a layout the SPA
 * router kept mounted), directly or inside another kept hidden branch, stay.
 */
export function krateCondReset(): void {
  const keep = new Set<DocumentFragment>();
  let grew = true;
  while (grew) {
    grew = false;
    for (const frag of detached) {
      if (keep.has(frag)) continue;
      const start = detachedStart.get(frag);
      if (!start) continue;
      const home = start.getRootNode();
      if (start.isConnected || keep.has(home as DocumentFragment)) {
        keep.add(frag);
        grew = true;
      }
    }
  }
  for (const frag of Array.from(detached)) if (!keep.has(frag)) detached.delete(frag);
}

function findCondEnd(start: Comment): Comment | null {
  const want = '/' + (start.nodeValue || '');
  for (let n = start.nextSibling; n; n = n.nextSibling) {
    if (n.nodeType === 8 && n.nodeValue === want) return n as Comment;
  }
  return null;
}

/**
 * Shows the consequent (`show` true) or alternate branch of the conditional
 * whose start marker is `start`. `tpl` is the conditional's hoisted template
 * (null when it is missing, in which case the other branch is empty and the
 * markers are assumed to hold the branch matching the first call). Template
 * content is only taken when first shown, so its nodes stay findable by
 * hydration bindings registered after kbindCond.
 */
export function krateCondSwap(start: Comment, show: boolean, tpl: HTMLTemplateElement | null): void {
  const node = start as CondStart;
  const want: 'c' | 'a' = show ? 'c' : 'a';
  let st = node.__krateCond;
  if (!st) {
    const held = tpl ? tpl.getAttribute('data-kb') : null;
    const shown: 'c' | 'a' = held === 'c' ? 'a' : held === 'a' ? 'c' : want;
    st = { shown, other: null, tpl, end: findCondEnd(start) };
    node.__krateCond = st;
  }
  if (st.shown === want) return;
  const parent = start.parentNode;
  if (!parent) return;
  if (!st.end || st.end.parentNode !== parent) st.end = findCondEnd(start);
  const end = st.end;
  // Elements of the branch coming back that are still running their exit
  // return to their places first, so they are not swapped out again.
  if (st.other) krateRestoreKept(st.other);
  const out = document.createDocumentFragment();
  let n = start.nextSibling;
  while (n && n !== end) {
    const next = n.nextSibling;
    // An element kept for its exit animation stays until it has finished.
    if (n.nodeType !== 1 || !krateKeepForExit(n as Element, out)) out.appendChild(n);
    n = next;
  }
  // React order: refs of the outgoing branch detach before the incoming
  // branch's refs attach.
  krateRefsLeave(out);
  // A hidden branch takes its portal content with it.
  kratePortalsLeave(out);
  let incoming = st.other;
  if (!incoming) {
    incoming = document.createDocumentFragment();
    if (st.tpl) {
      incoming.appendChild(st.tpl.content);
      // An SVG branch is wrapped in an <svg> so it parses in the SVG
      // namespace; unwrap it.
      if (st.tpl.getAttribute('data-kns') === 'svg') {
        const wrap = incoming.firstChild as Element | null;
        if (wrap && wrap.nodeType === 1) {
          while (wrap.firstChild) incoming.insertBefore(wrap.firstChild, wrap);
          incoming.removeChild(wrap);
        }
      }
    }
  }
  detached.delete(incoming);
  // React focuses an autoFocus element when it mounts (and renders no
  // autofocus attribute on the client).
  const auto = incoming.querySelector('[autofocus]') as HTMLElement | null;
  krateMountFields(incoming);
  const portals = kratePortalsIn(incoming);
  parent.insertBefore(incoming, end);
  kratePortalsEnter(portals);
  st.other = out;
  detached.add(out);
  detachedStart.set(out, start);
  st.shown = want;
  krateRefsEnter();
  if (auto) {
    auto.removeAttribute('autofocus');
    auto.focus();
  }
}

const URL_ATTRS: Record<string, true> = { href: true, src: true, action: true, formaction: true, 'xlink:href': true };

// Matches React 19's isJavaScriptProtocol: leading C0 controls/spaces, and
// tab/CR/LF anywhere inside the scheme, case-insensitively.
// eslint-disable-next-line no-control-regex
const JS_URL = /^[\u0000-\u001F ]*j[\r\n\t]*a[\r\n\t]*v[\r\n\t]*a[\r\n\t]*s[\r\n\t]*c[\r\n\t]*r[\r\n\t]*i[\r\n\t]*p[\r\n\t]*t[\r\n\t]*:/i;

/** The replacement React 19 (and the Krate compiler) uses for javascript: URLs. */
export const BLOCKED_URL = "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')";

/** Neutralizes a javascript: URL written to a URL-valued attribute. */
export function krateSanitizeAttr(attr: string, value: string): string {
  if (URL_ATTRS[attr.toLowerCase()] && JS_URL.test(value)) return BLOCKED_URL;
  return value;
}
