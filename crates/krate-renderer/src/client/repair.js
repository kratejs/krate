// "krate:repair": for a document that is not what the server sent, because a
// script or an extension changed it before the page was live. Loaded only then.

const key = (n) => (n.nodeType === 1 ? `${n.localName} ${n.id} ${n.getAttribute('class') || ''}` : n.nodeType === 8 ? '!' + n.data : '#');
const kind = (n) => (n.nodeType === 1 ? n.localName : n.nodeType === 8 ? '!' + n.data : '#');

// Pairs of two lists of children, in order: a longest run of equal ones, and
// between those the first of the same kind.
function pairs(a, b) {
  const out = new Map();
  let from = 0;
  let to = 0;
  while (from < a.length && from < b.length && key(a[from]) === key(b[from])) out.set(a[from], b[from++]);
  to = from;
  const ends = [a.length, b.length];
  while (ends[0] > from && ends[1] > to && key(a[ends[0] - 1]) === key(b[ends[1] - 1])) out.set(a[--ends[0]], b[--ends[1]]);
  const x = a.slice(from, ends[0]);
  const y = b.slice(to, ends[1]);
  if (x.length * y.length > 1e6) return out;
  const kx = x.map(key);
  const ky = y.map(key);
  const best = Array.from({ length: x.length + 1 }, () => new Uint32Array(y.length + 1));
  for (let i = x.length; i--;) {
    for (let j = y.length; j--;) best[i][j] = kx[i] === ky[j] ? best[i + 1][j + 1] + 1 : Math.max(best[i + 1][j], best[i][j + 1]);
  }
  let gapX = [];
  let gapY = [];
  const close = () => {
    for (const n of gapX) {
      const at = gapY.findIndex((m) => kind(m) === kind(n));
      if (at === -1) continue;
      out.set(n, gapY[at]);
      gapY = gapY.slice(at + 1);
    }
    gapX = [];
    gapY = [];
  };
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && kx[i] === ky[j]) {
      close();
      out.set(x[i++], y[j++]);
    } else if (j >= y.length || (i < x.length && best[i + 1][j] >= best[i][j + 1])) gapX.push(x[i++]);
    else gapY.push(y[j++]);
  }
  close();
  return out;
}

// Makes the children of `live` those of `want`; what is not from the server
// goes to `away`.
function align(want, live, away) {
  const all = [...want.childNodes];
  const found = pairs(all, [...live.childNodes]);
  const stay = new Set(found.values());
  // What replaced all that the server had is not put back next to it.
  const replaced = !found.size && all.length > 0;
  let after = null;
  for (let n = live.lastChild, prev; n; n = prev) {
    prev = n.previousSibling;
    if (stay.has(n)) after = n;
    else {
      if (!replaced && n.nodeType === 1) away.push([n, live, after]);
      n.remove();
    }
  }
  let at = live.firstChild;
  for (const n of all) {
    const to = found.get(n);
    if (!to) live.insertBefore(document.importNode(n, true), at);
    else {
      at = to.nextSibling;
      if (n.nodeType === 3) {
        if (to.data !== n.data) to.data = n.data;
      } else if (n.nodeType === 1 && !/^(noscript|script|style|template|iframe)$/.test(n.localName)) align(n, to, away);
    }
  }
}

/** Gives a function that puts back what others added. */
export async function repair(root) {
  const res = await fetch(location.href);
  const doc = new DOMParser().parseFromString(await res.text(), 'text/html');
  const want = doc.getElementById(root.id);
  const away = [];
  if (want) align(want, root, away);
  return () => {
    for (const [n, parent, after] of away) parent.insertBefore(n, after && after.parentNode === parent ? after : null);
  };
}
