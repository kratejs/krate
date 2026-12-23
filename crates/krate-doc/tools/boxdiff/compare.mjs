// Compares the element report of krate-doc with the Chromium reference.
//
//   node compare.mjs <chromium.json> <krate-doc.json> [--out result.json]
//
// Elements are paired in document order. Excluded from the box comparison:
//   - elements not rendered in both engines (display: none on the element or
//     an ancestor),
//   - elements that are display: contents in both (they have no box),
//   - descendants of an inline <svg> (krate-doc draws an <svg> as one replaced
//     box and lays out nothing inside it),
//   - inline boxes with nothing in them (an empty span, a br): Chromium gives
//     them a zero-width rectangle, krate-doc has no rectangle for them.
// The body of a closed <details> counts as not rendered (Chromium keeps
// boxes for it without showing them).
// Inline boxes (display: inline, not replaced) are compared like any other
// box since krate-doc reports the content area of their font, as Chromium
// does. BOXDIFF_INLINE_BY_CENTRE=1 restores the earlier rule (horizontal
// extent and vertical centre only) from when it reported the line box.
// font-family is the font actually used. Chromium names a web font by the
// name inside the file, krate-doc by its @font-face name, so the two count as
// equal when krate-doc's name is in the element's font-family list and
// Chromium's is not, or comes later in it.
// An element rendered by only one engine counts as a mismatch at every
// tolerance.
// `local` counts elements whose size and position inside the parent both
// agree: the measure that leaves out offsets inherited from an ancestor or an
// earlier sibling's ancestor. `first` is the first element in document order
// where a mismatch starts (a wrong size none of whose children has a wrong
// size, or a right size at the wrong place in its parent); what follows it on
// the page is usually displaced by it.
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import { PROPS } from './props.mjs';

export const TOLERANCES = [1, 3, 10];
const INLINE_BY_CENTRE = process.env.BOXDIFF_INLINE_BY_CENTRE === '1';
const REPLACED = new Set(['img', 'svg', 'video', 'canvas', 'iframe', 'object', 'embed', 'picture']);
const CONTROLS = new Set(['input', 'button', 'select', 'textarea', 'progress', 'meter', 'details', 'summary']);

const sig = (e) => `${e.tag}${e.id ? '#' + e.id : ''}${e.class.length ? '.' + e.class.join('.') : ''}`;
// Group key: the tag and the classes, without ids and without the hashed
// suffixes that differ per page.
const group = (e) => `${e.tag}${e.class.length ? '.' + e.class.slice(0, 4).join('.') : ''}`;

// Pairs two element lists in document order. Returns the pairs and where
// the trees stop agreeing. After a disagreement it looks a short way ahead on
// either side for the next element both lists have.
export function align(a, b) {
  const pairs = [];
  const breaks = [];
  let i = 0;
  let j = 0;
  const same = (x, y) => x.tag === y.tag;
  const strong = (x, y) => x.tag === y.tag && x.id === y.id && x.class.join(' ') === y.class.join(' ');
  while (i < a.length && j < b.length) {
    if (same(a[i], b[j])) {
      pairs.push([i++, j++]);
      continue;
    }
    let found = null;
    for (let d = 1; d <= 400 && !found; d++) {
      for (let di = 0; di <= d; di++) {
        const dj = d - di;
        if (i + di < a.length && j + dj < b.length && strong(a[i + di], b[j + dj])) {
          // Two in a row, so a common tag such as div does not resync early.
          const ni = i + di + 1;
          const nj = j + dj + 1;
          if (ni >= a.length || nj >= b.length || same(a[ni], b[nj])) {
            found = [di, dj];
            break;
          }
        }
      }
    }
    breaks.push({
      chromium_index: i,
      krate_index: j,
      chromium: sig(a[i]),
      krate: sig(b[j]),
      skipped: found ? { chromium: found[0], krate: found[1] } : null,
    });
    if (!found) break;
    i += found[0];
    j += found[1];
  }
  return { pairs, breaks, unpaired: { chromium: a.length - pairs.length, krate: b.length - pairs.length } };
}

const isInlineBox = (e) => e.style.display === 'inline' && !REPLACED.has(e.tag) && !CONTROLS.has(e.tag);

function annotate(list) {
  for (const e of list) {
    const p = e.parent >= 0 ? list[e.parent] : null;
    // `skipped` marks content Chromium lays out but does not show, such as
    // the body of a closed <details>, which krate-doc treats as display: none.
    e.rendered = e.style.display !== 'none' && e.style.display !== '' && !e.skipped && (!p || p.rendered);
    e.inSvg = !!p && (p.tag === 'svg' || p.inSvg);
  }
}

// The nearest ancestor that has a box of its own.
function boxParent(list, e) {
  let p = e.parent >= 0 ? list[e.parent] : null;
  while (p && p.style.display === 'contents') p = p.parent >= 0 ? list[p.parent] : null;
  return p;
}

const nums = (s) => (s.match(/-?\d*\.?\d+(?:e-?\d+)?/g) || []).map(Number);

function parseColor(s) {
  let m = /^rgba?\(([^)]+)\)$/.exec(s);
  if (m) {
    const n = nums(m[1]);
    if (n.length >= 3) return [n[0], n[1], n[2], n.length > 3 ? n[3] : 1];
  }
  m = /^color\(srgb ([^)]+)\)$/.exec(s);
  if (m) {
    const n = nums(m[1]);
    if (n.length >= 3) return [n[0] * 255, n[1] * 255, n[2] * 255, n.length > 3 ? n[3] : 1];
  }
  return null;
}

// Whether two computed values mean the same thing.
export function sameValue(prop, a, b, list) {
  if (a === b) return true;
  if (prop === 'color' || prop === 'background-color') {
    const x = parseColor(a);
    const y = parseColor(b);
    if (x && y) {
      // A fully transparent colour has no visible channels.
      if (x[3] === 0 && y[3] === 0) return true;
      return Math.abs(x[3] - y[3]) <= 0.02 && [0, 1, 2].every((i) => Math.abs(x[i] - y[i]) <= 1.5);
    }
  }
  if (prop === 'font-family') {
    if (a.toLowerCase() === b.toLowerCase()) return true;
    const names = (list || '').toLowerCase().split(',').map((n) => n.trim().replace(/^["']|["']$/g, ''));
    const ia = names.indexOf(a.toLowerCase());
    const ib = names.indexOf(b.toLowerCase());
    return ib !== -1 && (ia === -1 || ib < ia);
  }
  if (prop === 'transform') {
    if (a === 'none' || b === 'none') return false;
  }
  if (prop.endsWith('-radius')) {
    // "4px" and "4px 4px" are the same corner.
    const x = nums(a);
    const y = nums(b);
    const ex = x.length === 1 ? [x[0], x[0]] : x;
    const ey = y.length === 1 ? [y[0], y[0]] : y;
    if (ex.length === ey.length && ex.length > 0 && a.replace(/[\d.\s-]/g, '').replace(/(px)+/, 'px') === b.replace(/[\d.\s-]/g, '').replace(/(px)+/, 'px')) {
      return ex.every((v, i) => Math.abs(v - ey[i]) <= 0.1);
    }
  }
  // Same text apart from numbers, and the numbers agree.
  const shape = (s) => s.replace(/-?\d*\.?\d+(?:e-?\d+)?/g, '#').replace(/\s+/g, ' ');
  if (shape(a) === shape(b)) {
    const x = nums(a);
    const y = nums(b);
    return x.length === y.length && x.every((v, i) => Math.abs(v - y[i]) <= Math.max(0.1, Math.abs(v) * 0.002));
  }
  return false;
}

function bump(map, key, example) {
  let g = map.get(key);
  if (!g) map.set(key, (g = { count: 0, example }));
  g.count++;
  return g;
}

export function comparePage(chromium, krate) {
  const C = chromium.elements;
  const K = krate.elements;
  annotate(C);
  annotate(K);
  const { pairs, breaks, unpaired } = align(C, K);

  const out = {
    page: chromium.page,
    viewport: chromium.viewport,
    elements: { chromium: C.length, krate: K.length, paired: pairs.length },
    tree: { same: breaks.length === 0 && C.length === K.length, breaks: breaks.slice(0, 5), unpaired },
    excluded: { not_rendered: 0, display_contents: 0, inside_svg: 0, empty_inline: 0 },
    compared: 0,
    abs: { 1: 0, 3: 0, 10: 0 },
    rel_pos: { 1: 0, 3: 0, 10: 0 },
    size: { 1: 0, 3: 0, 10: 0 },
    local: { 1: 0, 3: 0, 10: 0 },
    first: null,
    render_differs: 0,
    mismatch_1px: { total: 0, inherited: 0, shifted: 0, width: 0, height: 0, both: 0, render: 0 },
    causes: { total: 0, text_width: 0, text_height: 0, text_both: 0, replaced: 0, control: 0, box: 0, render: 0, position: 0 },
    document: { chromium: chromium.document, krate: krate.document },
    props: {},
    prop_compared: 0,
    groups: [],
  };
  for (const p of PROPS) out.props[p] = { differ: 0, pairs: new Map() };
  const groups = new Map();

  // First pass: per pair deltas.
  const info = new Map();
  for (const [ci, ki] of pairs) {
    const c = C[ci];
    const k = K[ki];
    if (!c.rendered && !k.rendered) {
      out.excluded.not_rendered++;
      continue;
    }
    if (c.inSvg) {
      out.excluded.inside_svg++;
      continue;
    }
    if (c.style.display === 'contents' && k.style.display === 'contents') {
      out.excluded.display_contents++;
      continue;
    }
    // An inline box with nothing in it (an empty span, a br): zero width in
    // Chromium and no fragment at all in krate-doc, which reports no rectangle.
    if (c.rendered && k.rendered && isInlineBox(c) && isInlineBox(k) && c.rect[2] === 0 && k.rect.every((v) => v === 0)) {
      out.excluded.empty_inline++;
      continue;
    }
    const d = { ci, ki, renderDiffers: c.rendered !== k.rendered };
    if (!d.renderDiffers) {
      const [cx, , cw] = c.rect;
      const [kx, , kw] = k.rect;
      let [, cy, , ch] = c.rect;
      let [, ky, , kh] = k.rect;
      if (INLINE_BY_CENTRE && isInlineBox(c) && isInlineBox(k)) {
        d.inline = true;
        // Same centre, one common height.
        cy += ch / 2;
        ky += kh / 2;
        ch = kh = 0;
      }
      d.abs = Math.max(Math.abs(cx - kx), Math.abs(cy - ky), Math.abs(cx + cw - kx - kw), Math.abs(cy + ch - ky - kh));
      d.dw = kw - cw;
      d.dh = kh - ch;
      d.size = Math.max(Math.abs(d.dw), Math.abs(d.dh));
      const cp = boxParent(C, c);
      const kp = boxParent(K, k);
      // An inline parent is measured from its centre line as well.
      const top = (p) => (INLINE_BY_CENTRE && isInlineBox(p) ? p.rect[1] + p.rect[3] / 2 : p.rect[1]);
      const crx = cp ? cx - cp.rect[0] : cx;
      const cry = cp ? cy - top(cp) : cy;
      const krx = kp ? kx - kp.rect[0] : kx;
      const kry = kp ? ky - top(kp) : ky;
      d.rdx = krx - crx;
      d.rdy = kry - cry;
      d.rel = Math.max(Math.abs(d.rdx), Math.abs(d.rdy));
    }
    info.set(ci, d);
  }

  // Children of each compared element, to find where a mismatch starts.
  const kids = new Map();
  for (const ci of info.keys()) {
    const p = C[ci].parent;
    if (p >= 0) {
      if (!kids.has(p)) kids.set(p, []);
      kids.get(p).push(ci);
    }
  }

  for (const [ci, d] of info) {
    const c = C[ci];
    const k = K[d.ki];
    out.compared++;
    const example = () => ({
      page: chromium.page,
      index: ci,
      element: sig(c),
      chromium: c.rect.map((v) => Math.round(v * 100) / 100),
      krate: k.rect.map((v) => Math.round(v * 100) / 100),
      display: [c.style.display, k.style.display],
    });
    const first = (kind) => {
      if (out.first) return;
      const r2 = (v) => Math.round(v * 100) / 100;
      const trail = [];
      for (let p = boxParent(C, c); p && trail.length < 4; p = boxParent(C, p)) trail.push(sig(p).slice(0, 40));
      out.first = { ...example(), kind, group: `${kind}:${group(c)}`, dw: r2(d.dw || 0), dh: r2(d.dh || 0), dx: r2(d.rdx || 0), dy: r2(d.rdy || 0), inside: trail };
    };
    if (d.renderDiffers) {
      first('render');
      out.render_differs++;
      out.mismatch_1px.total++;
      out.mismatch_1px.render++;
      out.causes.total++;
      out.causes.render++;
      bump(groups, `render:${group(c)}`, example()).kind = 'render';
    } else {
      for (const t of TOLERANCES) {
        if (d.abs <= t) out.abs[t]++;
        if (d.rel <= t) out.rel_pos[t]++;
        if (d.size <= t) out.size[t]++;
        if (d.size <= t && d.rel <= t) out.local[t]++;
      }
      if (d.abs > 1) {
        const m = out.mismatch_1px;
        m.total++;
        if (d.size <= 1 && d.rel <= 1) m.inherited++;
        else if (d.size <= 1) m.shifted++;
        else if (Math.abs(d.dh) <= 1) m.width++;
        else if (Math.abs(d.dw) <= 1) m.height++;
        else m.both++;
      }
      // Where mismatches start: a wrong size none of whose children has a
      // wrong size, or a wrong position inside the parent with a right size.
      const childWrong = (kids.get(ci) || []).some((x) => {
        const cd = info.get(x);
        return cd.renderDiffers || cd.size > 1;
      });
      if (d.size > 1 && !childWrong) {
        out.causes.total++;
        let kind;
        if (REPLACED.has(c.tag)) kind = 'replaced';
        else if (CONTROLS.has(c.tag)) kind = 'control';
        else if (c.text > 0) kind = Math.abs(d.dh) <= 1 ? 'text_width' : Math.abs(d.dw) <= 1 ? 'text_height' : 'text_both';
        else kind = 'box';
        out.causes[kind]++;
        first(kind);
        const g = bump(groups, `${kind}:${group(c)}`, example());
        g.kind = kind;
        g.sum_dw = (g.sum_dw || 0) + d.dw;
        g.sum_dh = (g.sum_dh || 0) + d.dh;
      } else if (d.size <= 1 && d.rel > 1) {
        // Moved inside its parent although its own size is right: an earlier
        // sibling or the parent's alignment is off. Counted, not ranked
        // first, since the sibling is usually listed already.
        out.causes.position++;
        first('position');
        const g = bump(groups, `position:${group(c)}`, example());
        g.kind = 'position';
        g.sum_dx = (g.sum_dx || 0) + d.rdx;
        g.sum_dy = (g.sum_dy || 0) + d.rdy;
      }
    }
    if (c.rendered && k.rendered) {
      out.prop_compared++;
      for (const p of PROPS) {
        const a = c.style[p] ?? '';
        const b = k.style[p] ?? '';
        if (!sameValue(p, a, b, c.style['font-family-list'])) {
          const s = out.props[p];
          s.differ++;
          const key = `${a} | ${b}`;
          const e = s.pairs.get(key);
          if (e) e.count++;
          else s.pairs.set(key, { count: 1, chromium: a, krate: b, element: sig(c), index: ci });
        }
      }
    }
  }

  for (const p of PROPS) {
    const s = out.props[p];
    s.pairs = [...s.pairs.values()].sort((x, y) => y.count - x.count).slice(0, 8);
  }
  out.groups = [...groups.entries()]
    .map(([key, g]) => ({ key, ...g }))
    .sort((x, y) => y.count - x.count)
    .slice(0, 60);
  return out;
}

export const pct = (n, d) => (d ? `${((100 * n) / d).toFixed(1)}%` : '-');

function main() {
  const args = process.argv.slice(2);
  const files = args.filter((a) => !a.startsWith('--'));
  const outIndex = args.indexOf('--out');
  if (files.length < 2) {
    console.error('usage: compare.mjs <chromium.json> <krate-doc.json> [--out result.json]');
    process.exit(2);
  }
  const positional = outIndex !== -1 ? files.filter((f) => f !== args[outIndex + 1]) : files;
  const r = comparePage(JSON.parse(fs.readFileSync(positional[0], 'utf8')), JSON.parse(fs.readFileSync(positional[1], 'utf8')));
  if (outIndex !== -1) fs.writeFileSync(args[outIndex + 1], JSON.stringify(r, null, 1));
  const n = r.compared;
  console.log(`${r.page}: ${r.elements.chromium} elements (krate-doc ${r.elements.krate}), tree ${r.tree.same ? 'same' : 'DIFFERS'}`);
  console.log(`  excluded: ${JSON.stringify(r.excluded)}; compared ${n}; rendered by one engine only ${r.render_differs}`);
  for (const [name, key] of [['absolute', 'abs'], ['parent-relative position', 'rel_pos'], ['size', 'size'], ['size and parent-relative position', 'local']]) {
    console.log(`  ${name}: ${TOLERANCES.map((t) => `${pct(r[key][t], n)} within ${t}px`).join(', ')}`);
  }
  console.log(`  mismatches over 1px: ${JSON.stringify(r.mismatch_1px)}`);
  console.log(`  where they start: ${JSON.stringify(r.causes)}`);
  if (r.first) console.log(`  first: #${r.first.index} ${r.first.element} ${r.first.kind} dw ${r.first.dw} dh ${r.first.dh} dx ${r.first.dx} dy ${r.first.dy} chromium ${JSON.stringify(r.first.chromium)} krate ${JSON.stringify(r.first.krate)}`);
  console.log(`  page size: chromium ${r.document.chromium.width}x${r.document.chromium.height}, krate-doc ${r.document.krate.width}x${r.document.krate.height}`);
  for (const p of PROPS) {
    const s = r.props[p];
    if (s.differ) console.log(`  ${p}: ${s.differ} differ, e.g. ${s.pairs.slice(0, 3).map((x) => `[${x.chromium}] vs [${x.krate}] x${x.count} (${x.element})`).join('; ')}`);
  }
  for (const g of r.groups.slice(0, 25)) {
    const e = g.example;
    const delta = g.sum_dw !== undefined ? ` mean dw ${(g.sum_dw / g.count).toFixed(1)} dh ${(g.sum_dh / g.count).toFixed(1)}` : g.sum_dx !== undefined ? ` mean dx ${(g.sum_dx / g.count).toFixed(1)} dy ${(g.sum_dy / g.count).toFixed(1)}` : '';
    console.log(`  ${String(g.count).padStart(4)} ${g.key}${delta}  e.g. #${e.index} ${e.element} chromium ${JSON.stringify(e.chromium)} krate ${JSON.stringify(e.krate)} ${e.display.join('/')}`);
  }
  for (const b of r.tree.breaks) console.log(`  tree: chromium #${b.chromium_index} ${b.chromium} vs krate-doc #${b.krate_index} ${b.krate}`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
