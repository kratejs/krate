// HTML elements, form controls, activation behaviour and the entry the
// engine calls for every DOM event.

function reflect(proto, prop, attr, kind, fallback) {
  const d = { enumerable: true, configurable: true };
  switch (kind) {
    case 'bool':
      d.get = function () {
        return n.attr(this[kId], attr) !== undefined;
      };
      d.set = function (v) {
        if (v) this.setAttribute(attr, '');
        else this.removeAttribute(attr);
      };
      break;
    case 'int':
      d.get = function () {
        const v = n.attr(this[kId], attr);
        const i = v === undefined ? NaN : parseInt(v, 10);
        return Number.isNaN(i) ? fallback : i;
      };
      d.set = function (v) {
        this.setAttribute(attr, String(Math.trunc(Number(v)) || 0));
      };
      break;
    case 'url':
      d.get = function () {
        const v = n.attr(this[kId], attr);
        if (v === undefined) return '';
        try {
          return new URL(v, documentTarget.baseURI).href;
        } catch {
          return v;
        }
      };
      d.set = function (v) {
        this.setAttribute(attr, String(v));
      };
      break;
    default:
      d.get = function () {
        const v = n.attr(this[kId], attr);
        return v === undefined ? fallback || '' : v;
      };
      d.set = function (v) {
        this.setAttribute(attr, v === null && kind === 'nullable' ? '' : String(v));
      };
  }
  Object.defineProperty(proto, prop, d);
}

function focusableByDefault(el) {
  switch (el[kLocal]) {
    case 'a':
    case 'area':
      return n.attr(el[kId], 'href') !== undefined;
    case 'button':
    case 'select':
    case 'textarea':
    case 'summary':
    case 'iframe':
      return true;
    case 'input':
      return n.attr(el[kId], 'type') !== 'hidden';
    default:
      return n.attr(el[kId], 'contenteditable') !== undefined;
  }
}

class HTMLElement extends Element {
  constructor() {
    super();
    // Upgrade the existing element through the custom element constructor.
    // oxlint-disable-next-line eslint/no-constructor-return
    return constructCustom(new.target);
  }
  get style() {
    const s = stateOf(this);
    if (s.style === undefined) s.style = new Proxy(new CSSStyleDeclaration(this), styleHandler);
    return s.style;
  }
  set style(v) {
    this.setAttribute('style', v);
  }
  get dataset() {
    const s = stateOf(this);
    if (s.dataset === undefined) s.dataset = new Proxy(this, datasetHandler);
    return s.dataset;
  }
  get hidden() {
    return n.attr(this[kId], 'hidden') !== undefined;
  }
  set hidden(v) {
    if (v) this.setAttribute('hidden', v === 'until-found' ? 'until-found' : '');
    else this.removeAttribute('hidden');
  }
  get tabIndex() {
    const v = n.attr(this[kId], 'tabindex');
    const i = v === undefined ? NaN : parseInt(v, 10);
    if (!Number.isNaN(i)) return i;
    return focusableByDefault(this) ? 0 : -1;
  }
  set tabIndex(v) {
    this.setAttribute('tabindex', String(Math.trunc(Number(v)) || 0));
  }
  get draggable() {
    const v = n.attr(this[kId], 'draggable');
    if (v === 'true' || v === 'false') return v === 'true';
    return this[kLocal] === 'img' || (this[kLocal] === 'a' && n.attr(this[kId], 'href') !== undefined);
  }
  set draggable(v) {
    this.setAttribute('draggable', v ? 'true' : 'false');
  }
  get contentEditable() {
    const v = n.attr(this[kId], 'contenteditable');
    if (v === undefined) return 'inherit';
    const l = v.toLowerCase();
    return l === '' ? 'true' : l === 'true' || l === 'false' || l === 'plaintext-only' ? l : 'inherit';
  }
  set contentEditable(v) {
    const l = String(v).toLowerCase();
    if (l === 'inherit') this.removeAttribute('contenteditable');
    else if (l === 'true' || l === 'false' || l === 'plaintext-only') this.setAttribute('contenteditable', l);
    else throw domError('SyntaxError', `Failed to set the 'contentEditable' property on 'HTMLElement': The value provided ('${v}') is not one of 'true', 'false', 'plaintext-only', or 'inherit'.`);
  }
  get isContentEditable() {
    for (let el = this; el !== null && el.nodeType === 1; el = el.parentNode) {
      const v = n.attr(el[kId], 'contenteditable');
      if (v !== undefined) return v !== 'false';
    }
    return false;
  }
  get inert() {
    return n.attr(this[kId], 'inert') !== undefined;
  }
  set inert(v) {
    if (v) this.setAttribute('inert', '');
    else this.removeAttribute('inert');
  }
  get popover() {
    const k = n.popKind(this[kId]);
    return k === undefined ? null : k;
  }
  set popover(v) {
    if (v === null || v === undefined) this.removeAttribute('popover');
    else this.setAttribute('popover', String(v));
  }
  showPopover(options) {
    const source = options && typeof options === 'object' && options.source ? options.source : null;
    showPopover(this, source, true);
  }
  hidePopover() {
    hidePopover(this, true, true, true);
  }
  togglePopover(options) {
    const force = typeof options === 'boolean' ? options : options && typeof options === 'object' ? options.force : undefined;
    const source = options && typeof options === 'object' && options.source ? options.source : null;
    const open = n.popOpen(this[kId]) === 1;
    if (open && force !== true) hidePopover(this, true, true, true);
    else if (!open && force !== false) showPopover(this, source, true);
    else checkPopover(this, open, true);
    return n.popOpen(this[kId]) === 1;
  }
  get innerText() {
    return this.textContent;
  }
  set innerText(v) {
    const text = v === null || v === undefined ? '' : String(v);
    if (!text.includes('\n')) {
      this.textContent = text;
      return;
    }
    const frag = documentTarget.createDocumentFragment();
    text.split('\n').forEach((line, i) => {
      if (i > 0) frag.appendChild(documentTarget.createElement('br'));
      if (line !== '') frag.appendChild(documentTarget.createTextNode(line));
    });
    replaceAll(this, frag);
  }
  get outerText() {
    return this.textContent;
  }
  get offsetParent() {
    return wrap(n.offsets(this[kId])[4], this);
  }
  get offsetLeft() {
    return n.offsets(this[kId])[0];
  }
  get offsetTop() {
    return n.offsets(this[kId])[1];
  }
  get offsetWidth() {
    return n.offsets(this[kId])[2];
  }
  get offsetHeight() {
    return n.offsets(this[kId])[3];
  }
  click() {
    if (this.disabled === true) return;
    const ev = new PointerEvent('click', { bubbles: true, cancelable: true, composed: true, view: windowTarget, detail: 0 });
    scriptDispatch(this, ev);
  }
  focus(options) {
    if (!this.isConnected) return;
    if (n.focus(this[kId]) === 1 && !(options && options.preventScroll)) n.intoViewIfNeeded(this[kId]);
  }
  blur() {
    if (n.active() === this[kId]) n.blur();
  }
  get nonce() {
    return n.attr(this[kId], 'nonce') || '';
  }
  set nonce(v) {
    this.setAttribute('nonce', v);
  }
  get autofocus() {
    return n.attr(this[kId], 'autofocus') !== undefined;
  }
  set autofocus(v) {
    if (v) this.setAttribute('autofocus', '');
    else this.removeAttribute('autofocus');
  }
}
for (const [prop, attr] of [['title', 'title'], ['lang', 'lang'], ['dir', 'dir'], ['accessKey', 'accesskey'], ['enterKeyHint', 'enterkeyhint'], ['inputMode', 'inputmode']]) {
  reflect(HTMLElement.prototype, prop, attr);
}
defineHandlers(HTMLElement.prototype, HANDLER_NAMES);

class HTMLUnknownElement extends HTMLElement {}
HTMLUnknownProto = HTMLUnknownElement.prototype;

class SVGElement extends Element {
  get style() {
    return Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'style').get.call(this);
  }
  set style(v) {
    this.setAttribute('style', v);
  }
  get dataset() {
    return Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'dataset').get.call(this);
  }
  get tabIndex() {
    const v = n.attr(this[kId], 'tabindex');
    const i = v === undefined ? NaN : parseInt(v, 10);
    return Number.isNaN(i) ? -1 : i;
  }
  set tabIndex(v) {
    this.setAttribute('tabindex', String(v));
  }
  get className() {
    const el = this;
    return {
      get baseVal() {
        return n.attr(el[kId], 'class') || '';
      },
      set baseVal(v) {
        el.setAttribute('class', v);
      },
      get animVal() {
        return n.attr(el[kId], 'class') || '';
      },
      toString() {
        return n.attr(el[kId], 'class') || '';
      },
    };
  }
  set className(v) {
    this.setAttribute('class', v);
  }
  get ownerSVGElement() {
    for (let p = this.parentNode; p !== null; p = p.parentNode) if (p[kLocal] === 'svg') return p;
    return null;
  }
  get viewportElement() {
    return this.ownerSVGElement;
  }
  focus() {
    if (this.isConnected) n.focus(this[kId]);
  }
  blur() {
    if (n.active() === this[kId]) n.blur();
  }
  getBBox() {
    const r = n.rect(this[kId]);
    return new DOMRect(0, 0, r[2], r[3]);
  }
}
defineHandlers(SVGElement.prototype, HANDLER_NAMES);
SVGProto = SVGElement.prototype;
class SVGGraphicsElement extends SVGElement {}
class SVGSVGElement extends SVGGraphicsElement {}
class SVGTextContentElement extends SVGGraphicsElement {
  getComputedTextLength() {
    return n.svgTextMetrics(this[kId])[4];
  }
}
class SVGTextPositioningElement extends SVGTextContentElement {}
class SVGTextElement extends SVGTextPositioningElement {
  getBBox() {
    const r = n.svgTextMetrics(this[kId]);
    return new DOMRect(r[0], r[1], r[2], r[3]);
  }
}
class MathMLElement extends Element {}

// Path measuring as Blink does it (its path traversal state), in single
// precision: a curve is split until its control polygon is as long as its
// chord, relative to the size of the curve. A page that writes a length it
// measured into the DOM gets the digits a browser gives.
const f32 = Math.fround;
const mid32 = (a, b) => [f32(f32(a[0] + b[0]) / 2), f32(f32(a[1] + b[1]) / 2)];
const line32 = (a, b) => {
  const dx = f32(b[0] - a[0]);
  const dy = f32(b[1] - a[1]);
  return f32(Math.sqrt(f32(f32(dx * dx) + f32(dy * dy))));
};
const dot32 = (p) => f32(f32(p[0] * p[0]) + f32(p[1] * p[1]));

// Path data as the moves, lines and flattened curves a traversal meets.
// A curve keeps its pieces (start, end, and the length up to its end, in
// the order the traversal sums them), or none when it is too small to be
// measured. Walking a path for every point a page asks for was the cost of
// a page that searches along a path each frame.
function measurePath(d) {
  const ops = [];
  // The pieces of a quadratic (3 points) or cubic (4 points) curve.
  const curve = (c) => {
    const cubic = c.length === 4;
    const scale = cubic ? (dot32(c[0]) + dot32(c[1]) + dot32(c[2]) + dot32(c[3])) / 16 : (dot32(c[0]) + dot32(c[1]) + dot32(c[2])) / 9;
    const pieces = [];
    if (scale < 1e-16) return pieces;
    const stack = [];
    let length = 0;
    let cur = c;
    let depth = 0;
    for (;;) {
      const last = cur[cur.length - 1];
      const polygon = cubic ? f32(f32(line32(cur[0], cur[1]) + line32(cur[1], cur[2])) + line32(cur[2], cur[3])) : f32(line32(cur[0], cur[1]) + line32(cur[1], cur[2]));
      const gap = f32(polygon - line32(cur[0], last));
      if ((gap * gap) / scale > 1e-16 && depth < 20) {
        depth++;
        if (cubic) {
          const m = mid32(cur[1], cur[2]);
          const l1 = mid32(cur[0], cur[1]);
          const l2 = mid32(l1, m);
          const r2 = mid32(cur[2], cur[3]);
          const r1 = mid32(r2, m);
          const e = mid32(l2, r1);
          stack.push([[e, r1, r2, cur[3]], depth]);
          cur = [cur[0], l1, l2, e];
        } else {
          const l = mid32(cur[0], cur[1]);
          const r = mid32(cur[1], cur[2]);
          const e = mid32(l, r);
          stack.push([[e, r, cur[2]], depth]);
          cur = [cur[0], l, e];
        }
      } else {
        length = f32(length + polygon);
        pieces.push([cur[0], last, length]);
        if (stack.length === 0) break;
        [cur, depth] = stack.pop();
      }
    }
    return pieces;
  };
  const moveTo = (p) => ops.push({ kind: 0, p });
  const lineTo = (p) => ops.push({ kind: 1, p });
  const curveTo = (c) => ops.push({ kind: 2, p: c[c.length - 1], pieces: curve(c) });

  const tokens = String(d).match(/[a-zA-Z]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g) || [];
  let i = 0;
  let cmd = '';
  let last = '';
  let control = [0, 0];
  let start = [0, 0];
  let pen = [0, 0];
  const num = () => f32(parseFloat(tokens[i++]));
  while (i < tokens.length) {
    if (/[a-zA-Z]/.test(tokens[i])) cmd = tokens[i++];
    else if (cmd === 'M') cmd = 'L';
    else if (cmd === 'm') cmd = 'l';
    else if (cmd === '' || cmd === 'Z' || cmd === 'z') break;
    const upper = cmd.toUpperCase();
    const rel = cmd !== upper;
    const at = () => {
      const x = num();
      const y = num();
      return rel ? [f32(pen[0] + x), f32(pen[1] + y)] : [x, y];
    };
    switch (upper) {
      case 'M':
        pen = at();
        start = pen;
        moveTo(pen);
        break;
      case 'L':
        pen = at();
        lineTo(pen);
        break;
      case 'H': {
        const x = num();
        pen = [rel ? f32(pen[0] + x) : x, pen[1]];
        lineTo(pen);
        break;
      }
      case 'V': {
        const y = num();
        pen = [pen[0], rel ? f32(pen[1] + y) : y];
        lineTo(pen);
        break;
      }
      case 'C':
      case 'S': {
        const from = pen;
        const c1 = upper === 'C' ? at() : last === 'C' || last === 'S' ? [f32(2 * pen[0] - control[0]), f32(2 * pen[1] - control[1])] : pen;
        const c2 = at();
        const end = at();
        control = c2;
        pen = end;
        curveTo([from, c1, c2, end]);
        break;
      }
      case 'Q':
      case 'T': {
        const from = pen;
        const q = upper === 'Q' ? at() : last === 'Q' || last === 'T' ? [f32(2 * pen[0] - control[0]), f32(2 * pen[1] - control[1])] : pen;
        const end = at();
        control = q;
        pen = end;
        curveTo([from, q, end]);
        break;
      }
      case 'A': {
        // Arcs are measured along their chord.
        i += 5;
        pen = at();
        lineTo(pen);
        break;
      }
      case 'Z':
        pen = start;
        lineTo(pen);
        break;
      default:
        i = tokens.length;
    }
    last = upper;
  }
  return ops;
}

// The measured paths of the data a page measured last, with the running
// total after every operation and where the pen is then.
const measuredPaths = new Map();
function measured(d) {
  const key = String(d);
  let path = measuredPaths.get(key);
  if (path === undefined) {
    const ops = measurePath(key);
    const totals = [];
    const pens = [];
    let total = 0;
    let current = [0, 0];
    for (const op of ops) {
      if (op.kind === 0) {
        current = op.p;
      } else if (op.kind === 1) {
        total = f32(total + line32(current, op.p));
        current = op.p;
      } else {
        const pieces = op.pieces;
        if (pieces.length > 0) {
          total = f32(total + pieces[pieces.length - 1][2]);
          current = pieces[pieces.length - 1][1];
        }
      }
      totals.push(total);
      pens.push(current);
    }
    // The length as a walk without a point to find sums it: there a curve
    // too small to be measured still moves the pen to its end.
    let length = 0;
    current = [0, 0];
    for (const op of ops) {
      if (op.kind === 1) length = f32(length + line32(current, op.p));
      else if (op.kind === 2 && op.pieces.length > 0) length = f32(length + op.pieces[op.pieces.length - 1][2]);
      current = op.p;
    }
    path = { ops, totals, pens, length };
    if (measuredPaths.size >= 16) measuredPaths.delete(measuredPaths.keys().next().value);
    measuredPaths.set(key, path);
  }
  return path;
}

// Walks path data. Without `desired` returns the total length; with it,
// the point at that length: where a walk from the start stops, which is
// the first operation whose running total reaches it (the totals never
// fall), found by bisection.
function traversePath(d, desired) {
  const { ops, totals, pens, length } = measured(d);
  if (desired === undefined) return length;
  let lo = 0;
  let hi = ops.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (totals[mid] >= desired) hi = mid;
    else lo = mid + 1;
  }
  if (lo === ops.length) return ops.length === 0 ? [0, 0] : pens[ops.length - 1];
  const op = ops[lo];
  let total = lo === 0 ? 0 : totals[lo - 1];
  let current = lo === 0 ? [0, 0] : pens[lo - 1];
  let previous = current;
  if (op.kind === 0) {
    current = op.p;
  } else if (op.kind === 1) {
    total = f32(total + line32(current, op.p));
    current = op.p;
  } else {
    let length = 0;
    for (const piece of op.pieces) {
      length = piece[2];
      previous = piece[0];
      current = piece[1];
      if (f32(total + length) > desired) break;
    }
    total = f32(total + length);
  }
  const slope = f32(Math.atan2(f32(current[1] - previous[1]), f32(current[0] - previous[0])));
  const offset = f32(desired - total);
  return [f32(current[0] + f32(offset * f32(Math.cos(slope)))), f32(current[1] + f32(offset * f32(Math.sin(slope))))];
}

class SVGGeometryElement extends SVGGraphicsElement {
  getTotalLength() {
    return traversePath(n.attr(this[kId], 'd') || '');
  }
  getPointAtLength(distance) {
    const p = traversePath(n.attr(this[kId], 'd') || '', f32(Math.max(0, Number(distance) || 0)));
    return { x: p[0], y: p[1], w: 1, z: 0 };
  }
  isPointInFill() {
    return false;
  }
  isPointInStroke() {
    return false;
  }
  get pathLength() {
    return { baseVal: 0, animVal: 0 };
  }
}
class SVGPathElement extends SVGGeometryElement {}
svgClasses.set('svg', SVGSVGElement.prototype);
svgClasses.set('text', SVGTextElement.prototype);
svgClasses.set('path', SVGPathElement.prototype);

function define(names, cls) {
  for (const name of names.split(' ')) elementClasses.set(name, cls.prototype);
  return cls;
}
function plain(className, names, strings, bools, urls) {
  const cls = { [className]: class extends HTMLElement {} }[className];
  for (const s of strings || []) reflect(cls.prototype, s, s.toLowerCase());
  for (const b of bools || []) reflect(cls.prototype, b, b.toLowerCase(), 'bool');
  for (const u of urls || []) reflect(cls.prototype, u, u.toLowerCase(), 'url');
  define(names, cls);
  globalThis[className] = cls;
  return cls;
}

define(
  'abbr address article aside b bdi bdo cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav noscript rp rt ruby s samp section small strong sub summary sup u var wbr search',
  HTMLElement
);
plain('HTMLHtmlElement', 'html');
plain('HTMLHeadElement', 'head');
plain('HTMLBodyElement', 'body');
plain('HTMLTitleElement', 'title');
plain('HTMLDivElement', 'div', ['align']);
plain('HTMLSpanElement', 'span');
plain('HTMLParagraphElement', 'p', ['align']);
plain('HTMLHeadingElement', 'h1 h2 h3 h4 h5 h6', ['align']);
plain('HTMLPreElement', 'pre listing xmp');
plain('HTMLQuoteElement', 'blockquote q', [], [], ['cite']);
plain('HTMLBRElement', 'br');
plain('HTMLHRElement', 'hr');
plain('HTMLUListElement', 'ul');
plain('HTMLOListElement', 'ol', ['type'], ['reversed']);
plain('HTMLLIElement', 'li');
plain('HTMLDListElement', 'dl');
plain('HTMLMenuElement', 'menu');
plain('HTMLTableElement', 'table');
plain('HTMLTableSectionElement', 'thead tbody tfoot');
plain('HTMLTableRowElement', 'tr');
plain('HTMLTableCellElement', 'td th', ['scope', 'headers', 'abbr']);
plain('HTMLTableColElement', 'col colgroup');
plain('HTMLTableCaptionElement', 'caption');
plain('HTMLPictureElement', 'picture');
plain('HTMLSourceElement', 'source', ['type', 'media', 'srcset', 'sizes'], [], ['src']);
plain('HTMLMetaElement', 'meta', ['name', 'content', 'media']);
plain('HTMLBaseElement', 'base', ['target'], [], ['href']);
plain('HTMLStyleElement', 'style', ['media', 'type'], ['disabled']);
plain('HTMLIFrameElement', 'iframe', ['name', 'srcdoc', 'loading', 'allow', 'width', 'height'], [], ['src']);
plain('HTMLEmbedElement', 'embed', ['type', 'width', 'height'], [], ['src']);
plain('HTMLObjectElement', 'object', ['type', 'name', 'width', 'height'], [], ['data']);
plain('HTMLTimeElement', 'time', ['dateTime']);
plain('HTMLDataElement', 'data', ['value']);
plain('HTMLLegendElement', 'legend');
plain('HTMLOptGroupElement', 'optgroup', ['label'], ['disabled']);
class HTMLDataListElement extends HTMLElement {
  get options() {
    return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('option')]);
  }
}
define('datalist', HTMLDataListElement);
globalThis.HTMLDataListElement = HTMLDataListElement;
plain('HTMLMapElement', 'map', ['name']);
plain('HTMLTrackElement', 'track', ['kind', 'srclang', 'label'], ['default'], ['src']);
plain('HTMLSlotElement', 'slot', ['name']);
plain('HTMLModElement', 'ins del', ['dateTime'], [], ['cite']);
plain('HTMLMeterElement', 'meter');
plain('HTMLProgressElement', 'progress');
plain('HTMLOutputElement', 'output');
for (const p of ['colSpan', 'rowSpan']) reflect(HTMLTableCellElement.prototype, p, p.toLowerCase(), 'int', 1);
for (const p of ['value', 'max', 'min', 'low', 'high', 'optimum']) {
  for (const C of [HTMLMeterElement, HTMLProgressElement]) {
    Object.defineProperty(C.prototype, p, {
      get() {
        const v = parseFloat(n.attr(this[kId], p));
        return Number.isNaN(v) ? (p === 'max' ? 1 : 0) : v;
      },
      set(v) {
        this.setAttribute(p, String(v));
      },
      configurable: true,
      enumerable: true,
    });
  }
}

// Links: the URL decomposition members of `a` and `area`.
class HTMLAnchorElement extends HTMLElement {
  toString() {
    return this.href;
  }
  get text() {
    return this.textContent;
  }
  set text(v) {
    this.textContent = v;
  }
  get relList() {
    const s = stateOf(this);
    if (s.relList === undefined) s.relList = new Proxy(new DOMTokenList(this, 'rel'), tokenListHandler);
    return s.relList;
  }
}
reflect(HTMLAnchorElement.prototype, 'href', 'href', 'url');
for (const p of ['target', 'rel', 'download', 'hreflang', 'type', 'referrerPolicy', 'ping', 'name']) reflect(HTMLAnchorElement.prototype, p, p.toLowerCase());
for (const part of ['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin', 'username', 'password']) {
  Object.defineProperty(HTMLAnchorElement.prototype, part, {
    get() {
      const href = n.attr(this[kId], 'href');
      if (href === undefined) return part === 'protocol' ? ':' : '';
      try {
        return new URL(href, documentTarget.baseURI)[part];
      } catch {
        return part === 'protocol' ? ':' : '';
      }
    },
    set(v) {
      if (part === 'origin') return;
      try {
        const u = new URL(n.attr(this[kId], 'href') || '', documentTarget.baseURI);
        u[part] = v;
        this.setAttribute('href', u.href);
      } catch {}
    },
    enumerable: true,
    configurable: true,
  });
}
define('a', HTMLAnchorElement);
class HTMLAreaElement extends HTMLAnchorElement {}
define('area', HTMLAreaElement);

// A stylesheet link that enters the document loads: `load` when its file
// is there, `error` when it is not.
function linkInserted(link) {
  if (!link.isConnected) return;
  const rel = (n.attr(link[kId], 'rel') || '').toLowerCase().split(/\s+/);
  const href = n.attr(link[kId], 'href');
  if (href === undefined || !(rel.includes('stylesheet') || rel.includes('preload') || rel.includes('modulepreload'))) return;
  const s = stateOf(link);
  if (s.loaded === href) return;
  s.loaded = href;
  let url;
  try {
    url = new URL(href, documentTarget.baseURI).href;
  } catch {
    return;
  }
  queueTask(() => {
    if (!link.isConnected || n.attr(link[kId], 'href') !== href) return;
    const ev = new Event(n.exists(url) === 1 ? 'load' : 'error');
    ev._trusted = true;
    dispatch(link, ev, true);
  });
}

class HTMLLinkElement extends HTMLElement {
  _setAttr(name, value) {
    n.setAttr(this[kId], name, value);
    if (name === 'href' || name === 'rel') linkInserted(this);
  }
  get relList() {
    const s = stateOf(this);
    if (s.relList === undefined) s.relList = new Proxy(new DOMTokenList(this, 'rel'), tokenListHandler);
    return s.relList;
  }
  get sheet() {
    return null;
  }
}
reflect(HTMLLinkElement.prototype, 'href', 'href', 'url');
for (const p of ['rel', 'media', 'type', 'as', 'crossOrigin', 'integrity', 'hreflang', 'sizes', 'fetchPriority', 'referrerPolicy', 'imageSrcset', 'imageSizes']) reflect(HTMLLinkElement.prototype, p, p.toLowerCase());
reflect(HTMLLinkElement.prototype, 'disabled', 'disabled', 'bool');
define('link', HTMLLinkElement);

// An image a script gives a source loads in a task of its own: `load` when
// the file is there, `error` when it is not.
function imageInfo(img) {
  const s = stateOf(img);
  if (s.image === undefined) {
    const src = n.attr(img[kId], 'src');
    let info;
    if (src !== undefined && src !== '') {
      try {
        info = n.imageInfo(new URL(src, documentTarget.baseURI).href);
      } catch {}
    }
    s.image = info === undefined ? null : info;
  }
  return s.image;
}
function imageSourceChanged(img) {
  const s = stateOf(img);
  s.image = undefined;
  const token = (s.imageToken = (s.imageToken || 0) + 1);
  s.imagePending = true;
  queueTask(() => {
    if (s.imageToken !== token) return;
    s.imagePending = false;
    const src = n.attr(img[kId], 'src');
    if (src === undefined) return;
    const ev = new Event(src !== '' && imageInfo(img) !== null ? 'load' : 'error');
    ev._trusted = true;
    dispatch(img, ev, true);
  });
}

class HTMLImageElement extends HTMLElement {
  _setAttr(name, value) {
    n.setAttr(this[kId], name, value);
    if (name === 'src') imageSourceChanged(this);
  }
  get complete() {
    const src = n.attr(this[kId], 'src');
    return src === undefined || src === '' || !stateOf(this).imagePending;
  }
  get naturalWidth() {
    const info = imageInfo(this);
    return info === null ? 0 : info[0];
  }
  get naturalHeight() {
    const info = imageInfo(this);
    return info === null ? 0 : info[1];
  }
  get currentSrc() {
    return this.src;
  }
  decode() {
    return Promise.resolve();
  }
}
reflect(HTMLImageElement.prototype, 'src', 'src', 'url');
for (const p of ['alt', 'srcset', 'sizes', 'crossOrigin', 'useMap', 'loading', 'decoding', 'fetchPriority', 'referrerPolicy', 'name']) reflect(HTMLImageElement.prototype, p, p.toLowerCase());
for (const p of ['width', 'height']) {
  Object.defineProperty(HTMLImageElement.prototype, p, {
    get() {
      return n.offsets(this[kId])[p === 'width' ? 2 : 3];
    },
    set(v) {
      this.setAttribute(p, String(v));
    },
    enumerable: true,
    configurable: true,
  });
}
reflect(HTMLImageElement.prototype, 'isMap', 'ismap', 'bool');
define('img', HTMLImageElement);

class HTMLTemplateElement extends HTMLElement {
  get content() {
    const s = stateOf(this);
    if (s.content === undefined) s.content = wrap(n.content(this[kId]));
    return s.content;
  }
  get innerHTML() {
    return n.inner(this[kId]);
  }
  set innerHTML(html) {
    regroupRemoved(n.setInner(this[kId], html === null ? '' : String(html)));
  }
}
define('template', HTMLTemplateElement);

class HTMLScriptElement extends HTMLElement {
  get text() {
    return this.textContent;
  }
  set text(v) {
    this.textContent = v;
  }
  static supports(type) {
    return type === 'classic' || type === 'module' || type === 'importmap';
  }
}
reflect(HTMLScriptElement.prototype, 'src', 'src', 'url');
for (const p of ['type', 'charset', 'crossOrigin', 'integrity', 'referrerPolicy', 'fetchPriority']) reflect(HTMLScriptElement.prototype, p, p.toLowerCase());
for (const p of ['defer', 'noModule']) reflect(HTMLScriptElement.prototype, p, p.toLowerCase(), 'bool');
// A script made by a script is async until the attribute is touched.
Object.defineProperty(HTMLScriptElement.prototype, 'async', {
  get() {
    return n.attr(this[kId], 'async') !== undefined || stateOf(this).forceAsync === true;
  },
  set(v) {
    stateOf(this).forceAsync = false;
    if (v) this.setAttribute('async', '');
    else this.removeAttribute('async');
  },
  enumerable: true,
  configurable: true,
});
define('script', HTMLScriptElement);

class HTMLCanvasElement extends HTMLElement {
  getContext() {
    return null;
  }
  toDataURL() {
    return 'data:,';
  }
}
reflect(HTMLCanvasElement.prototype, 'width', 'width', 'int', 300);
reflect(HTMLCanvasElement.prototype, 'height', 'height', 'int', 150);
define('canvas', HTMLCanvasElement);

class HTMLMediaElement extends HTMLElement {
  get paused() {
    return true;
  }
  get currentTime() {
    return 0;
  }
  set currentTime(v) {}
  get duration() {
    return NaN;
  }
  get readyState() {
    return 0;
  }
  play() {
    return Promise.reject(domError('NotSupportedError', 'Media playback is not supported.'));
  }
  pause() {}
  load() {}
  canPlayType() {
    return '';
  }
}
reflect(HTMLMediaElement.prototype, 'src', 'src', 'url');
for (const p of ['controls', 'autoplay', 'loop', 'muted']) reflect(HTMLMediaElement.prototype, p, p, 'bool');
for (const p of ['preload', 'crossOrigin']) reflect(HTMLMediaElement.prototype, p, p.toLowerCase());
class HTMLVideoElement extends HTMLMediaElement {}
reflect(HTMLVideoElement.prototype, 'poster', 'poster', 'url');
reflect(HTMLVideoElement.prototype, 'playsInline', 'playsinline', 'bool');
class HTMLAudioElement extends HTMLMediaElement {}
define('video', HTMLVideoElement);
define('audio', HTMLAudioElement);

class HTMLDetailsElement extends HTMLElement {}
reflect(HTMLDetailsElement.prototype, 'open', 'open', 'bool');
reflect(HTMLDetailsElement.prototype, 'name', 'name');
define('details', HTMLDetailsElement);

// Dialogs open and close through the `open` attribute; a modal one is in
// the top layer (krate_doc::toplayer), which makes the rest of the page
// inert and raises it with Chromium's sheet.
class HTMLDialogElement extends HTMLElement {
  show() {
    if (this.open) return;
    const previous = documentTarget.activeElement;
    this.setAttribute('open', '');
    n.setPrevFocus(this[kId], previous && previous !== documentTarget.body ? previous[kId] : -1);
    this._focusFirst();
  }
  showModal() {
    if (this.open) {
      if (n.isModal(this[kId]) === 1) return;
      throw domError('InvalidStateError', "Failed to execute 'showModal' on 'HTMLDialogElement': The element already has an 'open' attribute, and therefore cannot be opened modally.");
    }
    if (!this.isConnected) throw domError('InvalidStateError', "Failed to execute 'showModal' on 'HTMLDialogElement': The element is not in a Document.");
    if (n.popOpen(this[kId]) === 1) throw domError('InvalidStateError', "Failed to execute 'showModal' on 'HTMLDialogElement': The dialog is already open as a Popover, and therefore cannot be opened as a modal dialog.");
    const previous = documentTarget.activeElement;
    this.setAttribute('open', '');
    n.setModal(this[kId], 1);
    for (const id of n.popHideUntil(-1)) hidePopover(wrap(id), false, true, false);
    n.setPrevFocus(this[kId], previous && previous !== documentTarget.body ? previous[kId] : -1);
    this._focusFirst();
  }
  _focusFirst() {
    const target = wrap(n.dialogFocus(this[kId]));
    if (target !== null) target.focus();
  }
  close(returnValue) {
    if (!this.open) return;
    const s = stateOf(this);
    if (returnValue !== undefined) s.returnValue = String(returnValue);
    this.removeAttribute('open');
    if (n.isModal(this[kId]) === 1) n.setModal(this[kId], 0);
    const previous = wrap(n.takePrevFocus(this[kId]));
    if (previous && previous.isConnected && typeof previous.focus === 'function') previous.focus();
    queueTask(() => dispatch(this, new Event('close'), true));
  }
  requestClose(returnValue) {
    if (!this.open) return;
    const ev = new Event('cancel', { cancelable: true });
    ev._trusted = true;
    if (dispatch(this, ev, false)) this.close(returnValue);
  }
  get returnValue() {
    return stateOf(this).returnValue || '';
  }
  set returnValue(v) {
    stateOf(this).returnValue = String(v);
  }
}
reflect(HTMLDialogElement.prototype, 'open', 'open', 'bool');
define('dialog', HTMLDialogElement);

// Form controls.

function formOwner(el) {
  const id = n.attr(el[kId], 'form');
  if (id !== undefined) {
    const f = documentTarget.getElementById(id);
    return f !== null && f[kLocal] === 'form' ? f : null;
  }
  return el.closest('form');
}

function labelsOf(el) {
  const out = [];
  const id = el.id;
  if (id !== '' && el.isConnected) for (const l of documentTarget.querySelectorAll(`label[for="${CSS.escape(id)}"]`)) out.push(l);
  const wrapping = el.closest('label');
  if (wrapping !== null && !out.includes(wrapping) && wrapping.getAttribute('for') === null) out.push(wrapping);
  return staticList(out);
}

function isDisabled(el) {
  if (n.attr(el[kId], 'disabled') !== undefined) return true;
  const fs = el.closest('fieldset[disabled]');
  if (fs === null) return false;
  const legend = fs.querySelector(':scope > legend');
  return !(legend !== null && legend.contains(el));
}

const validity = (el) => {
  const required = n.attr(el[kId], 'required') !== undefined;
  let valueMissing = false;
  if (required) {
    if (el.type === 'checkbox' || el.type === 'radio') valueMissing = !el.checked;
    else valueMissing = el.value === '';
  }
  const custom = stateOf(el).customValidity || '';
  let typeMismatch = false;
  let patternMismatch = false;
  let tooShort = false;
  let tooLong = false;
  const v = typeof el.value === 'string' ? el.value : '';
  if (v !== '') {
    if (el.type === 'email') typeMismatch = !/^[^\s@]+@[^\s@]+$/.test(v);
    if (el.type === 'url') {
      try {
        void new URL(v);
      } catch {
        typeMismatch = true;
      }
    }
    const pattern = n.attr(el[kId], 'pattern');
    if (pattern !== undefined) {
      try {
        patternMismatch = !new RegExp(`^(?:${pattern})$`, 'v').test(v);
      } catch {}
    }
    const min = parseInt(n.attr(el[kId], 'minlength'), 10);
    const max = parseInt(n.attr(el[kId], 'maxlength'), 10);
    const s = stateOf(el);
    if (s.dirty && !Number.isNaN(min) && v.length < min) tooShort = true;
    if (s.dirty && !Number.isNaN(max) && v.length > max) tooLong = true;
  }
  const customError = custom !== '';
  const [rangeUnderflow, rangeOverflow, stepMismatch, badInput] = el[kLocal] === 'input' && TEXT_TYPES.has(el.type) && !PLAIN_TYPES.has(el.type) ? n.numberValidity(el[kId], el.type, v) : [false, false, false, false];
  return {
    valueMissing,
    typeMismatch,
    patternMismatch,
    tooLong,
    tooShort,
    rangeUnderflow,
    rangeOverflow,
    stepMismatch,
    badInput,
    customError,
    valid: !(valueMissing || typeMismatch || patternMismatch || tooShort || tooLong || rangeUnderflow || rangeOverflow || stepMismatch || badInput || customError),
  };
};

// Chromium's messages for what is wrong with a control.
function validationMessage(el, v) {
  const type = (n.attr(el[kId], 'type') || '').toLowerCase();
  const value = typeof el.value === 'string' ? el.value : '';
  if (v.valueMissing) {
    if (el[kLocal] === 'input' && type === 'checkbox') return 'Please check this box if you want to proceed.';
    if (el[kLocal] === 'input' && type === 'radio') return 'Please select one of these options.';
    if (el[kLocal] === 'select') return 'Please select an item in the list.';
    return 'Please fill out this field.';
  }
  if (v.typeMismatch && type === 'email') {
    const at = value.indexOf('@');
    if (at === -1) return `Please include an '@' in the email address. '${value}' is missing an '@'.`;
    if (at === 0) return `Please enter a part followed by '@'. '${value}' is incomplete.`;
    if (at === value.length - 1) return `Please enter a part following '@'. '${value}' is incomplete.`;
    return 'Please enter an email address.';
  }
  if (v.typeMismatch && type === 'url') return 'Please enter a URL.';
  const units = value.length;
  if (v.tooShort) return `Please lengthen this text to ${n.attr(el[kId], 'minlength')} characters or more (you are currently using ${units} characters).`;
  if (v.tooLong) return `Please shorten this text to ${n.attr(el[kId], 'maxlength')} characters or less (you are currently using ${units} characters).`;
  if (v.badInput) return DATES.has(type) ? 'Please enter a valid value. The field is incomplete or has an invalid date.' : 'Please enter a number.';
  if (v.rangeUnderflow) return `Value must be greater than or equal to ${n.attr(el[kId], 'min')}.`;
  if (v.rangeOverflow) return `Value must be less than or equal to ${n.attr(el[kId], 'max')}.`;
  if (v.stepMismatch) return 'Please enter a valid value.';
  return 'Please match the requested format.';
}

const FormControl = {
  get form() {
    return formOwner(this);
  },
  get labels() {
    return labelsOf(this);
  },
  get disabled() {
    return n.attr(this[kId], 'disabled') !== undefined;
  },
  set disabled(v) {
    if (v) this.setAttribute('disabled', '');
    else this.removeAttribute('disabled');
  },
  get name() {
    return n.attr(this[kId], 'name') || '';
  },
  set name(v) {
    this.setAttribute('name', v);
  },
  get validity() {
    return validity(this);
  },
  get willValidate() {
    return !isDisabled(this);
  },
  get validationMessage() {
    const v = validity(this);
    if (v.valid) return '';
    return stateOf(this).customValidity || validationMessage(this, v);
  },
  checkValidity() {
    if (isDisabled(this) || validity(this).valid) return true;
    const ev = new Event('invalid', { cancelable: true });
    ev._trusted = true;
    dispatch(this, ev, false);
    return false;
  },
  reportValidity() {
    return this.checkValidity();
  },
  setCustomValidity(message) {
    stateOf(this).customValidity = String(message);
  },
};

const TEXT_TYPES = new Set(['text', 'search', 'tel', 'url', 'email', 'password', 'number', 'date', 'month', 'week', 'time', 'datetime-local', 'color', 'range']);
// Those whose value is any line of text.
const PLAIN_TYPES = new Set(['text', 'search', 'tel', 'url', 'email', 'password']);
const INPUT_TYPES = new Set([...TEXT_TYPES, 'hidden', 'checkbox', 'radio', 'file', 'submit', 'image', 'reset', 'button']);

const SELECTABLE = new Set(['text', 'search', 'tel', 'url', 'password', 'textarea']);
const DATES = new Set(['date', 'month', 'week', 'time', 'datetime-local']);

// The caret and selection of a text control. The document has them (`editing::field`).
const TextControl = {
  _sel() {
    if (!SELECTABLE.has(this.type)) return null;
    const s = n.fieldSel(this[kId]);
    if (s.length > 0) return s;
    // It was never laid out.
    const at = this.value.length;
    return [at, at, 0];
  },
  _select(start, end, back) {
    if (this._sel() === null) throw domError('InvalidStateError', `Failed to execute 'setSelectionRange' on 'HTMLInputElement': The input element's type ('${this.type}') does not support selection.`);
    if (n.setSel(this[kId], start, Math.max(start, end), back ? 1 : 0)) queueSelect(this);
  },
  get selectionStart() {
    const s = this._sel();
    return s === null ? null : s[0];
  },
  set selectionStart(v) {
    this._select(Number(v) >>> 0, Math.max(Number(v) >>> 0, this.selectionEnd), this.selectionDirection === 'backward');
  },
  get selectionEnd() {
    const s = this._sel();
    return s === null ? null : s[1];
  },
  set selectionEnd(v) {
    this._select(Math.min(this.selectionStart, Number(v) >>> 0), Number(v) >>> 0, this.selectionDirection === 'backward');
  },
  get selectionDirection() {
    const s = this._sel();
    return s === null ? null : s[2] === 1 ? 'backward' : 'forward';
  },
  set selectionDirection(v) {
    this._select(this.selectionStart, this.selectionEnd, v === 'backward');
  },
  setSelectionRange(start, end, direction) {
    this._select(Number(start) >>> 0, Number(end) >>> 0, direction === 'backward');
  },
  select() {
    if (this._sel() === null) return;
    if (n.setSel(this[kId], 0, this.value.length, 0) || this.value.length > 0) queueSelect(this);
    this.focus();
  },
  setRangeText(text, start, end, mode = 'preserve') {
    if (this._sel() === null) throw domError('InvalidStateError', "Failed to execute 'setRangeText' on 'HTMLInputElement': The input element's type does not support selection.");
    text = String(text);
    const v = this.value;
    let from = this.selectionStart;
    let to = this.selectionEnd;
    const a = Math.min(start === undefined ? from : start, v.length);
    const b = Math.min(end === undefined ? to : end, v.length);
    if (a > b) throw domError('IndexSizeError', "Failed to execute 'setRangeText' on 'HTMLInputElement': The provided start value is larger than the provided end value.");
    stateOf(this).dirty = true;
    n.setValue(this[kId], v.slice(0, a) + text + v.slice(b));
    const stop = a + text.length;
    const by = text.length - (b - a);
    if (mode === 'select') [from, to] = [a, stop];
    else if (mode === 'start') from = to = a;
    else if (mode === 'end') from = to = stop;
    else {
      from = from > b ? from + by : from > a ? a : from;
      to = to > b ? to + by : to > a ? stop : to;
    }
    n.setSel(this[kId], from, to, 0);
    queueSelect(this);
  },
};

// A value a script sets moves the caret, which somebody may listen for.
function caretMoved(el) {
  if (!watched.selection || DATES.has(el.type) || el.type === 'range' || el.type === 'color') return;
  userEvent({ kind: 1, type: 'selectionchange', target: el[kId], bubbles: true });
}

// `select` comes in a task of its own, once however often the selection changed.
const selecting = new Set();
function queueSelect(el) {
  if (selecting.has(el)) return;
  selecting.add(el);
  queueTask(() => {
    selecting.delete(el);
    const ev = new Event('select', { bubbles: true });
    ev._trusted = true;
    dispatch(el, ev, true);
  });
}

class HTMLInputElement extends HTMLElement {
  get type() {
    const t = (n.attr(this[kId], 'type') || 'text').toLowerCase();
    return INPUT_TYPES.has(t) ? t : 'text';
  }
  set type(v) {
    this.setAttribute('type', v);
  }
  get value() {
    const id = this[kId];
    const t = this.type;
    if (t === 'checkbox' || t === 'radio') {
      const a = n.attr(id, 'value');
      return a === undefined ? 'on' : a;
    }
    if (!TEXT_TYPES.has(t)) {
      if (t === 'file') return this.files.length === 0 ? '' : `C:\\fakepath\\${this.files[0].name}`;
      return n.attr(id, 'value') || '';
    }
    const v = n.value(id);
    const text = v !== undefined ? v : n.attr(id, 'value') || '';
    return PLAIN_TYPES.has(t) ? text : n.sanitize(id, t, text);
  }
  set value(v) {
    v = v === null || v === undefined ? '' : String(v);
    const t = this.type;
    if (!TEXT_TYPES.has(t)) {
      if (t !== 'file') this.setAttribute('value', v);
      else if (v !== '') throw domError('InvalidStateError', "Failed to set the 'value' property on 'HTMLInputElement': This input element accepts a filename, which may only be programmatically set to the empty string.");
      else stateOf(this).files = undefined;
      return;
    }
    stateOf(this).dirty = true;
    v = v.replace(/[\r\n]/g, '');
    if (t === 'email' || t === 'url') v = v.trim();
    const old = watched.selection ? this.value : '';
    // The user has not typed since `change` was last measured.
    const unedited = stateOf(this).focusValue === this.value;
    n.setValue(this[kId], PLAIN_TYPES.has(t) ? v : n.sanitize(this[kId], t, v));
    if (unedited) stateOf(this).focusValue = this.value;
    if (watched.selection && old !== this.value) caretMoved(this);
  }
  get defaultValue() {
    return n.attr(this[kId], 'value') || '';
  }
  set defaultValue(v) {
    this.setAttribute('value', v);
  }
  // The content attribute is the default value: it reaches the field only
  // while the user or a script has not set the value.
  _setAttr(name, value) {
    const id = this[kId];
    if (name === 'value' && stateOf(this).dirty && TEXT_TYPES.has(this.type)) {
      const keep = n.value(id);
      n.setAttr(id, name, value);
      if (keep !== undefined) n.setValue(id, keep);
      return;
    }
    if (name === 'checked' && !stateOf(this).dirtyChecked) {
      n.setAttr(id, name, value);
      n.setChecked(id, 1);
      return;
    }
    n.setAttr(id, name, value);
  }
  _delAttr(name) {
    const id = this[kId];
    if (name === 'value' && stateOf(this).dirty && TEXT_TYPES.has(this.type)) {
      const keep = n.value(id);
      n.delAttr(id, name);
      if (keep !== undefined) n.setValue(id, keep);
      return;
    }
    n.delAttr(id, name);
    if (name === 'checked' && !stateOf(this).dirtyChecked) n.setChecked(id, 0);
  }
  get checked() {
    const c = n.checked(this[kId]);
    return c === undefined ? n.attr(this[kId], 'checked') !== undefined : c === 1;
  }
  set checked(v) {
    stateOf(this).dirtyChecked = true;
    n.setChecked(this[kId], v ? 1 : 0);
  }
  get defaultChecked() {
    return n.attr(this[kId], 'checked') !== undefined;
  }
  set defaultChecked(v) {
    if (v) this.setAttribute('checked', '');
    else this.removeAttribute('checked');
  }
  get indeterminate() {
    return !!stateOf(this).indeterminate;
  }
  set indeterminate(v) {
    stateOf(this).indeterminate = !!v;
    n.setIndeterminate(this[kId], v ? 1 : 0);
  }
  get valueAsNumber() {
    const t = this.type;
    if (t === 'number' || t === 'range') return parseFloat(this.value);
    return DATES.has(t) ? n.dateNumber(t, this.value) : NaN;
  }
  set valueAsNumber(v) {
    const t = this.type;
    if (t === 'number' || t === 'range') this.value = Number.isNaN(v) ? '' : String(v);
    else if (DATES.has(t)) this.value = Number.isNaN(v) ? '' : n.dateText(t, Number(v));
    else throw domError('InvalidStateError', "Failed to set the 'valueAsNumber' property on 'HTMLInputElement': This input element does not support Number values.");
  }
  get valueAsDate() {
    const t = this.type;
    if (!DATES.has(t) || t === 'datetime-local') return null;
    const v = this.valueAsNumber;
    if (Number.isNaN(v)) return null;
    return new Date(t === 'month' ? Date.UTC(1970, v) : v);
  }
  set valueAsDate(v) {
    const t = this.type;
    if (!DATES.has(t) || t === 'datetime-local') throw domError('InvalidStateError', "Failed to set the 'valueAsDate' property on 'HTMLInputElement': This input element does not support Date values.");
    if (v === null || Number.isNaN(v.getTime())) this.value = '';
    else this.value = n.dateText(t, t === 'month' ? (v.getUTCFullYear() - 1970) * 12 + v.getUTCMonth() : v.getTime());
  }
  get files() {
    if (this.type !== 'file') return null;
    const s = stateOf(this);
    if (n.givenFiles !== undefined) n.givenFiles(this[kId], s);
    if (s.files === undefined) s.files = fileList([]);
    return s.files;
  }
  set files(v) {
    if (this.type === 'file' && v instanceof FileList) stateOf(this).files = v;
  }
  get list() {
    const id = n.attr(this[kId], 'list');
    const el = id === undefined ? null : documentTarget.getElementById(id);
    return el !== null && el[kLocal] === 'datalist' ? el : null;
  }
  stepUp(k = 1) {
    const t = this.type;
    if (t !== 'number' && t !== 'range' && !DATES.has(t)) throw domError('InvalidStateError', "Failed to execute 'stepUp' on 'HTMLInputElement': This form element does not have an allowed value step.");
    const v = n.stepped(this[kId], this.value, Number(k));
    if (v !== undefined) this.value = v;
  }
  stepDown(k = 1) {
    this.stepUp(-k);
  }
  showPicker() {
    n.showPicker(this[kId]);
  }
}
mixin(HTMLInputElement.prototype, FormControl);
mixin(HTMLInputElement.prototype, TextControl);
for (const p of ['placeholder', 'autocomplete', 'pattern', 'min', 'max', 'step', 'accept', 'alt', 'dirName', 'formAction', 'formEnctype', 'formMethod', 'formTarget', 'src']) reflect(HTMLInputElement.prototype, p, p.toLowerCase());
for (const p of ['required', 'readOnly', 'multiple', 'formNoValidate']) reflect(HTMLInputElement.prototype, p, p.toLowerCase(), 'bool');
reflect(HTMLInputElement.prototype, 'maxLength', 'maxlength', 'int', -1);
reflect(HTMLInputElement.prototype, 'minLength', 'minlength', 'int', -1);
reflect(HTMLInputElement.prototype, 'size', 'size', 'int', 20);
define('input', HTMLInputElement);

class HTMLTextAreaElement extends HTMLElement {
  get type() {
    return 'textarea';
  }
  get value() {
    const v = n.value(this[kId]);
    return v !== undefined ? v : this.textContent.replace(/^\n/, '');
  }
  set value(v) {
    const s = stateOf(this);
    s.dirty = true;
    const unedited = s.focusValue === this.value;
    n.setValue(this[kId], v === null || v === undefined ? '' : String(v).replace(/\r\n?/g, '\n'));
    if (unedited) s.focusValue = this.value;
  }
  get defaultValue() {
    return this.textContent;
  }
  set defaultValue(v) {
    this.textContent = v;
  }
  get textLength() {
    return this.value.length;
  }
}
mixin(HTMLTextAreaElement.prototype, FormControl);
mixin(HTMLTextAreaElement.prototype, TextControl);
for (const p of ['placeholder', 'autocomplete', 'wrap', 'dirName']) reflect(HTMLTextAreaElement.prototype, p, p.toLowerCase());
for (const p of ['required', 'readOnly']) reflect(HTMLTextAreaElement.prototype, p, p.toLowerCase(), 'bool');
reflect(HTMLTextAreaElement.prototype, 'rows', 'rows', 'int', 2);
reflect(HTMLTextAreaElement.prototype, 'cols', 'cols', 'int', 20);
reflect(HTMLTextAreaElement.prototype, 'maxLength', 'maxlength', 'int', -1);
reflect(HTMLTextAreaElement.prototype, 'minLength', 'minlength', 'int', -1);
define('textarea', HTMLTextAreaElement);

class HTMLButtonElement extends HTMLElement {
  get type() {
    const t = (n.attr(this[kId], 'type') || '').toLowerCase();
    return t === 'reset' || t === 'button' ? t : 'submit';
  }
  set type(v) {
    this.setAttribute('type', v);
  }
}
mixin(HTMLButtonElement.prototype, FormControl);
for (const p of ['value', 'formAction', 'formEnctype', 'formMethod', 'formTarget', 'popoverTargetAction']) reflect(HTMLButtonElement.prototype, p, p.toLowerCase());
reflect(HTMLButtonElement.prototype, 'formNoValidate', 'formnovalidate', 'bool');
define('button', HTMLButtonElement);

// The selected state of an option is state of the document's node once a
// script or the user chose (`n.selected`, `n.setSelected`); until then it
// is the `selected` attribute. The engine draws a select from that state,
// and a choice the user makes in its list arrives here the same way.
const selGet = (o) => {
  const v = n.selected(o[kId]);
  return v === undefined ? undefined : v === 1;
};
const selSet = (o, v) => n.setSelected(o[kId], v ? 1 : 0);
class HTMLOptionElement extends HTMLElement {
  get value() {
    const v = n.attr(this[kId], 'value');
    return v === undefined ? this.text : v;
  }
  set value(v) {
    this.setAttribute('value', v);
  }
  get text() {
    return this.textContent.replace(/[\t\n\f\r ]+/g, ' ').trim();
  }
  set text(v) {
    this.textContent = v;
  }
  get label() {
    const v = n.attr(this[kId], 'label');
    return v === undefined ? this.text : v;
  }
  set label(v) {
    this.setAttribute('label', v);
  }
  get selected() {
    const select = this.closest('select');
    if (select !== null) return selectedOptions(select).includes(this);
    const s = selGet(this);
    return s === undefined ? n.attr(this[kId], 'selected') !== undefined : s;
  }
  set selected(v) {
    const select = this.closest('select');
    if (select !== null) selectedOptions(select);
    selSet(this, !!v);
    if (select !== null && v && !select.multiple) for (const o of select.options) if (o !== this) selSet(o, false);
  }
  _setAttr(name, value) {
    n.setAttr(this[kId], name, value);
    // The attribute is the default: it selects until the choice changed.
    if (name === 'selected' && !stateOf(this).dirtySelected) selSet(this, true);
  }
  get defaultSelected() {
    return n.attr(this[kId], 'selected') !== undefined;
  }
  set defaultSelected(v) {
    if (v) this.setAttribute('selected', '');
    else this.removeAttribute('selected');
  }
  get index() {
    const select = this.closest('select');
    return select === null ? 0 : [...select.options].indexOf(this);
  }
  get form() {
    const select = this.closest('select');
    return select === null ? null : select.form;
  }
}
reflect(HTMLOptionElement.prototype, 'disabled', 'disabled', 'bool');
define('option', HTMLOptionElement);

// Selectedness is state of each option. It starts from the `selected`
// attributes, and a single select without one selects its first option
// that is not disabled: from then on that option stays the choice, also
// when the options are reordered.
function selectedOptions(select) {
  const options = [...select.querySelectorAll('option')];
  const multiple = n.attr(select[kId], 'multiple') !== undefined;
  for (const o of options) {
    if (selGet(o) === undefined) selSet(o, n.attr(o[kId], 'selected') !== undefined);
  }
  let chosen = options.filter((o) => selGet(o));
  if (multiple) return chosen;
  if (chosen.length > 1) {
    for (const o of chosen.slice(0, -1)) selSet(o, false);
    chosen = chosen.slice(-1);
  }
  if (chosen.length === 0 && !(select.size > 1)) {
    const first = options.find((o) => n.attr(o[kId], 'disabled') === undefined);
    if (first !== undefined) {
      selSet(first, true);
      chosen = [first];
    }
  }
  return chosen;
}

class HTMLSelectElement extends HTMLElement {
  get type() {
    return this.multiple ? 'select-multiple' : 'select-one';
  }
  get options() {
    const select = this;
    const s = stateOf(this);
    if (s.options === undefined) {
      const list = liveList(HTMLCollection.prototype, () => [...select.querySelectorAll('option')]);
      s.options = list;
    }
    return s.options;
  }
  get selectedOptions() {
    return liveList(HTMLCollection.prototype, () => selectedOptions(this));
  }
  get length() {
    return this.options.length;
  }
  item(i) {
    return this.options.item(i);
  }
  get selectedIndex() {
    const sel = selectedOptions(this);
    return sel.length === 0 ? -1 : [...this.options].indexOf(sel[0]);
  }
  set selectedIndex(i) {
    const options = [...this.options];
    options.forEach((o, k) => {
      selSet(o, k === Number(i));
    });
  }
  get value() {
    const sel = selectedOptions(this);
    return sel.length === 0 ? '' : sel[0].value;
  }
  set value(v) {
    v = String(v);
    let found = false;
    for (const o of this.options) {
      const hit = !found && o.value === v;
      selSet(o, hit);
      if (hit) found = true;
    }
  }
  add(option, before) {
    this.insertBefore(option, typeof before === 'number' ? this.options[before] || null : before || null);
  }
  showPicker() {}
}
mixin(HTMLSelectElement.prototype, FormControl);
for (const p of ['required', 'multiple']) reflect(HTMLSelectElement.prototype, p, p, 'bool');
reflect(HTMLSelectElement.prototype, 'size', 'size', 'int', 0);
reflect(HTMLSelectElement.prototype, 'autocomplete', 'autocomplete');
define('select', HTMLSelectElement);

class HTMLLabelElement extends HTMLElement {
  get form() {
    const c = this.control;
    return c === null ? null : c.form || null;
  }
  get control() {
    const id = n.attr(this[kId], 'for');
    if (id !== undefined) {
      const el = this.isConnected ? documentTarget.getElementById(id) : null;
      return el !== null && LABELABLE.has(el[kLocal]) ? el : null;
    }
    return this.querySelector('button,input:not([type=hidden]),meter,output,progress,select,textarea');
  }
}
const LABELABLE = new Set(['button', 'input', 'meter', 'output', 'progress', 'select', 'textarea']);
reflect(HTMLLabelElement.prototype, 'htmlFor', 'for');
define('label', HTMLLabelElement);

class HTMLFieldSetElement extends HTMLElement {
  get elements() {
    return liveList(HTMLCollection.prototype, () => [...this.querySelectorAll('button,fieldset,input,object,output,select,textarea')]);
  }
  get type() {
    return 'fieldset';
  }
}
mixin(HTMLFieldSetElement.prototype, FormControl);
define('fieldset', HTMLFieldSetElement);

function formControls(form) {
  const out = [];
  // The form's own tree: in a shadow tree the document does not find them.
  const tree = form.isConnected ? form.getRootNode() : documentTarget;
  for (const el of tree.querySelectorAll('button,fieldset,input,object,output,select,textarea')) if (formOwner(el) === form) out.push(el);
  return out;
}

// The entries a form submits, in tree order.
function formEntries(form, submitter) {
  const entries = [];
  for (const el of form.isConnected ? formControls(form) : [...form.querySelectorAll('button,input,select,textarea')]) {
    const name = n.attr(el[kId], 'name');
    if (name === undefined || name === '' || isDisabled(el)) continue;
    const tag = el[kLocal];
    if (tag === 'button' || (tag === 'input' && ['submit', 'image', 'reset', 'button'].includes(el.type))) {
      if (el === submitter && el.type === 'submit') entries.push([name, el.value]);
      continue;
    }
    if (tag === 'input') {
      const t = el.type;
      if ((t === 'checkbox' || t === 'radio') && !el.checked) continue;
      if (t === 'file') {
        if (el.files.length === 0) entries.push([name, new File([], '', { type: 'application/octet-stream' })]);
        for (const f of el.files) entries.push([name, f]);
        continue;
      }
      entries.push([name, el.value]);
    } else if (tag === 'select') {
      for (const o of selectedOptions(el)) if (!o.disabled) entries.push([name, o.value]);
    } else if (tag === 'textarea') {
      entries.push([name, el.value.replace(/\r?\n/g, '\r\n')]);
    }
  }
  return entries;
}

class HTMLFormElement extends HTMLElement {
  get elements() {
    const s = stateOf(this);
    if (s.elements === undefined) {
      const form = this;
      const list = Object.create(HTMLCollection.prototype);
      const all = () => formControls(form).filter((el) => !(el[kLocal] === 'input' && el.type === 'image'));
      list._all = all;
      list._get = (i) => all()[i] || null;
      list._len = () => all().length;
      s.elements = new Proxy(list, {
        get(target, p) {
          const i = indexProp(p);
          if (i >= 0) return target.item(i) || undefined;
          if (typeof p === 'string' && !(p in target)) return target.namedItem(p) || undefined;
          return Reflect.get(target, p, target);
        },
      });
    }
    return s.elements;
  }
  get length() {
    return this.elements.length;
  }
  submit() {
    submitForm(this, null);
  }
  requestSubmit(submitter) {
    requestSubmit(this, submitter || null);
  }
  reset() {
    const ev = new Event('reset', { bubbles: true, cancelable: true });
    ev._trusted = true;
    if (!dispatch(this, ev, false)) return;
    for (const el of formControls(this)) resetControl(el);
  }
  checkValidity() {
    let ok = true;
    for (const el of formControls(this)) if (typeof el.checkValidity === 'function' && el !== this && !el.checkValidity()) ok = false;
    return ok;
  }
  reportValidity() {
    return this.checkValidity();
  }
  get action() {
    const v = n.attr(this[kId], 'action');
    return new URL(v === undefined ? '' : v, documentTarget.baseURI).href;
  }
  set action(v) {
    this.setAttribute('action', v);
  }
  get method() {
    const m = (n.attr(this[kId], 'method') || 'get').toLowerCase();
    return m === 'post' || m === 'dialog' ? m : 'get';
  }
  set method(v) {
    this.setAttribute('method', v);
  }
  [Symbol.iterator]() {
    return formControls(this).values();
  }
}
for (const p of ['name', 'target', 'enctype', 'encoding', 'acceptCharset', 'autocomplete', 'rel']) reflect(HTMLFormElement.prototype, p, p === 'acceptCharset' ? 'accept-charset' : p === 'encoding' ? 'enctype' : p.toLowerCase());
reflect(HTMLFormElement.prototype, 'noValidate', 'novalidate', 'bool');
define('form', HTMLFormElement);

function resetControl(el) {
  const s = stateOf(el);
  const tag = el[kLocal];
  if (tag === 'input') {
    s.dirty = false;
    s.dirtyChecked = false;
    const t = el.type;
    if (t === 'checkbox' || t === 'radio') n.setChecked(el[kId], n.attr(el[kId], 'checked') !== undefined ? 1 : 0);
    else if (t === 'file') s.files = undefined;
    else if (TEXT_TYPES.has(t)) n.setValue(el[kId], PLAIN_TYPES.has(t) ? n.attr(el[kId], 'value') || '' : n.sanitize(el[kId], t, n.attr(el[kId], 'value') || ''));
    if (TEXT_TYPES.has(t)) caretMoved(el);
  } else if (tag === 'textarea') {
    s.dirty = false;
    n.setValue(el[kId], el.textContent);
  } else if (tag === 'select') {
    for (const o of el.options) selSet(o, n.attr(o[kId], 'selected') !== undefined);
    selectedOptions(el);
  }
}

// As a browser does on submit: the first control whose `invalid` nothing
// prevented gets the focus.
function validateForSubmit(form) {
  let ok = true;
  let first = null;
  for (const el of formControls(form)) {
    if (typeof el.checkValidity !== 'function' || el === form || isDisabled(el) || validity(el).valid) continue;
    ok = false;
    const ev = new Event('invalid', { cancelable: true });
    ev._trusted = true;
    if (dispatch(el, ev, false) && first === null) first = el;
  }
  if (first !== null) first.focus();
  return ok;
}

// Form submission: validation, the `submit` event, then the navigation.
function requestSubmit(form, submitter) {
  if (!form.isConnected) return;
  const novalidate = n.attr(form[kId], 'novalidate') !== undefined || (submitter !== null && n.attr(submitter[kId], 'formnovalidate') !== undefined);
  if (!novalidate && !validateForSubmit(form)) return;
  const ev = new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter });
  ev._trusted = true;
  if (dispatch(form, ev, false)) submitForm(form, submitter);
}

function submitForm(form, submitter) {
  const method = ((submitter && n.attr(submitter[kId], 'formmethod')) || n.attr(form[kId], 'method') || 'get').toLowerCase();
  if (method === 'dialog') {
    const dialog = form.closest('dialog');
    if (dialog !== null) dialog.close(submitter ? submitter.value : undefined);
    return;
  }
  const action = (submitter && n.attr(submitter[kId], 'formaction')) || n.attr(form[kId], 'action') || '';
  const url = new URL(action, documentTarget.baseURI);
  // Made this way so that `formdata` is told.
  const entries = new FormData(form, submitter);
  if (method === 'post') {
    n.log(2, `form submission with POST to ${url.pathname} is not supported by the native renderer`, '');
    return;
  }
  const params = new URLSearchParams();
  for (const [k, v] of entries) params.append(k, v);
  url.search = params.toString();
  navigateTo(url.href, false);
}

// Activation behaviour: what a click does besides running its listeners.
// Checkboxes and radio buttons change before the listeners run and change
// back when one of them prevents the default, as the HTML standard says.

function activationTarget(target) {
  for (let el = target; el !== null && el.nodeType === 1; el = el.parentNode) {
    switch (el[kLocal]) {
      case 'input': {
        const t = el.type;
        if (t === 'checkbox' || t === 'radio' || t === 'submit' || t === 'reset' || t === 'image') return el;
        return null;
      }
      case 'button':
      case 'label':
        return el;
      case 'a':
      case 'area':
        if (n.attr(el[kId], 'href') !== undefined) return el;
        break;
      case 'summary': {
        const p = el.parentNode;
        if (p !== null && p[kLocal] === 'details' && p.querySelector(':scope > summary') === el) return el;
        break;
      }
      case 'select':
      case 'textarea':
        return null;
      default:
    }
  }
  return null;
}

function radioGroup(el) {
  const name = n.attr(el[kId], 'name');
  if (name === undefined || name === '') return [];
  const form = formOwner(el);
  const out = [];
  for (const r of documentTarget.querySelectorAll(`input[type=radio][name="${CSS.escape(name)}"]`)) if (r !== el && formOwner(r) === form) out.push(r);
  return out;
}

function fireClick(target, ev, checkpoint) {
  const act = activationTarget(target);
  let undo = null;
  if (act !== null && act[kLocal] === 'input' && !isDisabled(act)) {
    const t = act.type;
    if (t === 'checkbox') {
      const was = act.checked;
      const s = stateOf(act);
      const wasDirty = s.dirtyChecked;
      const wasInd = s.indeterminate;
      s.dirtyChecked = true;
      s.indeterminate = false;
      if (wasInd) n.setIndeterminate(act[kId], 0);
      n.setChecked(act[kId], was ? 0 : 1);
      undo = () => {
        n.setChecked(act[kId], was ? 1 : 0);
        s.dirtyChecked = wasDirty;
        s.indeterminate = wasInd;
        if (wasInd) n.setIndeterminate(act[kId], 1);
      };
    } else if (t === 'radio') {
      const was = act.checked;
      const previous = was ? null : radioGroup(act).find((r) => r.checked) || null;
      const s = stateOf(act);
      s.dirtyChecked = true;
      if (!was) {
        if (previous !== null) n.setChecked(previous[kId], 0);
        n.setChecked(act[kId], 1);
      }
      undo = () => {
        if (was) return;
        n.setChecked(act[kId], 0);
        if (previous !== null) n.setChecked(previous[kId], 1);
      };
      undo.unchanged = was;
    }
  }
  const ok = dispatch(target, ev, checkpoint);
  if (!ok) {
    if (undo !== null) undo();
    return false;
  }
  if (act === null || (act[kLocal] !== 'a' && act[kLocal] !== 'label' && act[kLocal] !== 'summary' && isDisabled(act))) return true;
  switch (act[kLocal]) {
    case 'input': {
      const t = act.type;
      if (t === 'checkbox' || t === 'radio') {
        if (undo !== null && !undo.unchanged && act.isConnected) {
          const input = new Event('input', { bubbles: true, composed: true });
          input._trusted = ev._trusted;
          dispatch(act, input, checkpoint);
          const change = new Event('change', { bubbles: true });
          change._trusted = ev._trusted;
          dispatch(act, change, checkpoint);
        }
      } else if (t === 'file') {
        n.pickFiles(act[kId]);
      } else if (t === 'submit' || t === 'image') {
        const form = formOwner(act);
        if (form !== null) requestSubmit(form, act);
      } else if (t === 'reset') {
        const form = formOwner(act);
        if (form !== null) form.reset();
      }
      break;
    }
    case 'button': {
      if (invokePopover(act)) break;
      const form = formOwner(act);
      const t = act.type;
      if (form !== null && t === 'submit') requestSubmit(form, act);
      else if (form !== null && t === 'reset') form.reset();
      break;
    }
    case 'label': {
      const control = act.control;
      // A click inside the labeled control already reached it.
      if (control !== null && !control.contains(target) && !isDisabled(control)) {
        const inner = target.closest('a[href],button,input,select,textarea');
        if (inner === null || inner === act) {
          const click = new PointerEvent('click', { bubbles: true, cancelable: true, composed: true, view: windowTarget, detail: ev.detail });
          click._trusted = ev._trusted;
          control.focus();
          fireClick(control, click, checkpoint);
        }
      }
      break;
    }
    case 'a':
    case 'area':
      followLink(act, ev);
      break;
    case 'summary': {
      const details = act.parentNode;
      if (details.hasAttribute('open')) details.removeAttribute('open');
      else details.setAttribute('open', '');
      queueTask(() => dispatch(details, new ToggleEvent('toggle', { oldState: details.hasAttribute('open') ? 'closed' : 'open', newState: details.hasAttribute('open') ? 'open' : 'closed' }), true));
      break;
    }
    default:
  }
  return true;
}

// Popovers (the HTML standard's algorithms over the top layer of
// krate_doc::toplayer, the same the renderer runs for compiled logic).

function checkPopover(el, showing, throwing) {
  if (n.popKind(el[kId]) === undefined) {
    if (throwing) throw domError('NotSupportedError', "Failed to execute 'showPopover' on 'HTMLElement': Not supported on elements that do not have a valid value for the 'popover' attribute.");
    return false;
  }
  if ((n.popOpen(el[kId]) === 1) === showing) return false;
  if (!el.isConnected || (el[kLocal] === 'dialog' && el.hasAttribute('open'))) {
    if (throwing) throw domError('InvalidStateError', "Failed to execute 'showPopover' on 'HTMLElement': Invalid on popover elements which aren't connected.");
    return false;
  }
  return true;
}

const pendingToggles = new Map();
function queueToggle(el, opening) {
  const pending = pendingToggles.get(el);
  if (pending) {
    pending.newState = opening ? 'open' : 'closed';
    return;
  }
  const t = { oldState: opening ? 'closed' : 'open', newState: opening ? 'open' : 'closed' };
  pendingToggles.set(el, t);
  queueTask(() => {
    pendingToggles.delete(el);
    const ev = new ToggleEvent('toggle', { oldState: t.oldState, newState: t.newState });
    ev._trusted = true;
    dispatch(el, ev, true);
  });
}

function beforeToggle(el, opening) {
  const ev = new ToggleEvent('beforetoggle', { cancelable: opening, oldState: opening ? 'closed' : 'open', newState: opening ? 'open' : 'closed' });
  ev._trusted = true;
  return dispatch(el, ev, false);
}

function isAuto(el) {
  const k = n.popKind(el[kId]);
  return k === 'auto' || k === 'hint';
}

function showPopover(el, invoker, throwing) {
  if (!checkPopover(el, true, throwing)) return;
  if (!beforeToggle(el, true)) return;
  if (!checkPopover(el, true, false)) return;
  if (isAuto(el)) {
    let ancestor = invoker ? n.popAncestor(invoker[kId]) : -1;
    if (ancestor < 0 && el.parentNode) ancestor = n.popAncestor(el.parentNode[kId]);
    for (const id of n.popHideUntil(ancestor)) hidePopover(wrap(id), true, true, false);
    if (!checkPopover(el, true, false)) return;
  }
  const previous = documentTarget.activeElement;
  n.popSet(el[kId], 1, invoker ? invoker[kId] : -1);
  n.setPrevFocus(el[kId], previous && previous !== documentTarget.body ? previous[kId] : -1);
  const focus = wrap(n.autofocusIn(el[kId]));
  if (focus !== null) focus.focus();
  queueToggle(el, true);
}

function hidePopover(el, focusPrevious, events, throwing) {
  if (n.popKind(el[kId]) === undefined) {
    if (throwing) throw domError('NotSupportedError', "Failed to execute 'hidePopover' on 'HTMLElement': Not supported on elements that do not have a valid value for the 'popover' attribute.");
    return;
  }
  if (n.popOpen(el[kId]) !== 1) return;
  if (isAuto(el)) for (const id of n.popHideUntil(el[kId])) hidePopover(wrap(id), focusPrevious, events, false);
  if (events) {
    beforeToggle(el, false);
    if (n.popOpen(el[kId]) !== 1) return;
  }
  const active = documentTarget.activeElement;
  const focusInside = active !== null && el.contains(active);
  n.popSet(el[kId], 0, -1);
  const previous = wrap(n.takePrevFocus(el[kId]));
  if (events) queueToggle(el, false);
  if (focusPrevious && focusInside && previous !== null && previous.isConnected) previous.focus();
}

// A popovertarget button's activation.
function invokePopover(button) {
  const inv = n.popInvoked(button[kId]);
  if (inv === undefined) return false;
  const target = wrap(Number(inv[0]));
  const open = n.popOpen(target[kId]) === 1;
  if (inv[1] === 'show' || (inv[1] === 'toggle' && !open)) showPopover(target, button, false);
  else if (inv[1] === 'hide' || inv[1] === 'toggle') hidePopover(target, true, true, false);
  return true;
}

// Light dismiss: a press and a release in the same place close the auto
// popovers above it.
let pressPopover;
function lightDismiss(type, target) {
  if (target === null || target.nodeType !== 1) return;
  if (type === 'pointerdown') {
    pressPopover = n.popAncestor(target[kId]);
    return;
  }
  if (pressPopover === undefined) return;
  const down = pressPopover;
  pressPopover = undefined;
  const up = n.popAncestor(target[kId]);
  if (down !== up || n.popInvoked(target[kId]) !== undefined) return;
  for (const id of n.popHideUntil(up)) hidePopover(wrap(id), false, true, false);
}

// Escape: the topmost modal dialog or auto popover closes.
function closeWatcher() {
  const layer = n.topLayer();
  if (layer.length === 0) return;
  const top = wrap(layer[layer.length - 1]);
  if (n.isModal(top[kId]) === 1) top.requestClose();
  else {
    const stack = n.popHideUntil(-1);
    if (stack.length > 0) hidePopover(wrap(stack[0]), true, true, false);
  }
}

function followLink(a, ev) {
  const href = n.attr(a[kId], 'href');
  let url;
  try {
    url = new URL(href, documentTarget.baseURI);
  } catch {
    return;
  }
  const target = n.attr(a[kId], 'target');
  if (url.protocol === 'javascript:') return;
  const file = n.attr(a[kId], 'download');
  if (file !== undefined && (url.protocol === 'blob:' || url.protocol === 'data:' || url.origin === locationOrigin())) {
    n.download(url.href, file);
    return;
  }
  if ((target !== undefined && target !== '' && target !== '_self') || (ev && (ev.ctrlKey || ev.metaKey || ev.shiftKey)) || url.origin !== locationOrigin()) {
    n.openExternal(url.href);
    return;
  }
  navigateTo(url.href, false);
}

// Script dispatch. An event the engine knows travels through the engine's
// dispatcher, so that listeners of the host and of scripts see it in one
// order; any other event runs the same path here.

const ENGINE_EVENTS = new Set([
  'click',
  'dblclick',
  'contextmenu',
  'mousedown',
  'mouseup',
  'mousemove',
  'mouseover',
  'mouseout',
  'mouseenter',
  'mouseleave',
  'pointerdown',
  'pointerup',
  'pointermove',
  'pointerover',
  'pointerout',
  'pointerenter',
  'pointerleave',
  'pointercancel',
  'keydown',
  'keyup',
  'keypress',
  'input',
  'change',
  'focus',
  'blur',
  'focusin',
  'focusout',
  'wheel',
]);
let scripted = null;

function scriptDispatch(target, ev) {
  if (target[kId] !== undefined && ENGINE_EVENTS.has(ev._type) && hostListeners()) {
    if (ev._type !== 'click') {
      // Only a click a script dispatches has a default action (it activates
      // its target). Any other event is heard by the host's listeners and
      // the page's, and does nothing else: a `pointerup` makes no click.
      const prevented = n.notify(target[kId], ev._type, (ev._bubbles ? 1 : 0) | (ev._cancelable ? 2 : 0), ev.clientX || 0, ev.clientY || 0, ev.button || 0, ev.key || ev.data || '') === 1;
      if (prevented && ev._cancelable) ev._canceled = true;
      return runEvent(target, ev, false) && !prevented;
    }
    const previous = scripted;
    scripted = ev;
    try {
      n.dispatch(target[kId], ev._type, (ev._bubbles ? 1 : 0) | (ev._cancelable ? 2 : 0), ev.clientX || 0, ev.clientY || 0, ev.button || 0, ev.key || ev.data || '');
    } finally {
      scripted = previous;
    }
    return !ev._canceled;
  }
  return runEvent(target, ev, false);
}

// One event: listeners plus the default actions the script side owns.
function runEvent(target, ev, checkpoint) {
  // Only a click of the mouse's kind activates.
  if (ev._type === 'click' && ev instanceof MouseEvent && target[kId] !== undefined && target.nodeType === 1) return fireClick(target, ev, checkpoint);
  return dispatch(target, ev, checkpoint);
}

// The field an input method composes text in.
let composition = null;

const MOUSE_KIND = 1;
const KEY_KIND = 2;
const INPUT_KIND = 3;
const FOCUS_KIND = 4;
const WHEEL_KIND = 5;
const TOUCH_KIND = 6;

// The fingers that are down, by identifier.
const fingers = new Map();

function touchEvent(type, target, x, y, mods, code, bubbles, cancelable) {
  const id = Math.floor(code / 10) % 10000;
  const down = fingers.get(id);
  const at = type === 'touchstart' || down === undefined ? target : down.target;
  const [, , scrollX, scrollY] = n.vp();
  const touch = new Touch({ identifier: id, target: at, clientX: x, clientY: y, screenX: x, screenY: y, pageX: x + scrollX, pageY: y + scrollY, force: Math.floor(code / 100000) / 1000 });
  if (type === 'touchend' || type === 'touchcancel') fingers.delete(id);
  else fingers.set(id, touch);
  const touches = TouchList.from(fingers.values());
  const init = { bubbles, cancelable, composed: true, view: windowTarget, touches, targetTouches: TouchList.from(touches.filter((t) => t.target === at)), changedTouches: TouchList.of(touch), shiftKey: (mods & 1) !== 0, ctrlKey: (mods & 2) !== 0, altKey: (mods & 4) !== 0, metaKey: (mods & 8) !== 0 };
  return new TouchEvent(type, init);
}

// Which of several keys with one name it is.
function keyLocation(code) {
  const side = /^(?:Shift|Control|Alt|Meta)(Left|Right)$/.exec(code);
  if (side !== null) return side[1] === 'Left' ? 1 : 2;
  return code.startsWith('Numpad') ? 3 : 0;
}

// Called by the engine for every DOM event before its default action.
// Returns bit 1 when a listener prevented the default and bit 2 when the
// default action was run here.
function nativeEvent(id, type, kind, flags, x, y, button, buttons, mods, text, code, dx, dy, top) {
  const target = wrap(id);
  if (target === null) return 0;
  if (scripted !== null && scripted._type === type) {
    const ev = scripted;
    scripted = null;
    if ((flags & 8) !== 0 && ev._cancelable) ev._canceled = true;
    runEvent(target, ev, false);
    // The engine's own default actions are for input from the user.
    return (ev._canceled ? 1 : 0) | 2;
  }
  const bubbles = (flags & 1) !== 0;
  const cancelable = (flags & 2) !== 0;
  const checkpoint = top === 1;
  let ev;
  switch (kind) {
    case MOUSE_KIND: {
      // 0 is the mouse.
      const code = type.startsWith('pointer') || type === 'click' || type === 'contextmenu' ? n.pointer() : 0;
      const init = {
        bubbles,
        cancelable,
        composed: true,
        view: windowTarget,
        detail: type === 'click' || type === 'mousedown' || type === 'mouseup' || type === 'dblclick' ? n.clicks() : 0,
        clientX: x,
        clientY: y,
        screenX: x,
        screenY: y,
        button,
        buttons,
        shiftKey: (mods & 1) !== 0,
        ctrlKey: (mods & 2) !== 0,
        altKey: (mods & 4) !== 0,
        metaKey: (mods & 8) !== 0,
        pointerId: code ? Math.floor(code / 10) % 10000 : 1,
        pointerType: code ? (code % 2 === 0 ? 'pen' : 'touch') : 'mouse',
        pressure: code ? Math.floor(code / 100000) / 1000 : buttons ? 0.5 : 0,
        isPrimary: code % 10 < 3,
      };
      ev = type.startsWith('pointer') || type === 'click' || type === 'contextmenu' ? new PointerEvent(type, init) : new MouseEvent(type, init);
      break;
    }
    case TOUCH_KIND:
      ev = touchEvent(type, target, x, y, mods, n.pointer(), bubbles, cancelable);
      break;
    case WHEEL_KIND:
      ev = new WheelEvent(type, { bubbles, cancelable, composed: true, view: windowTarget, clientX: x, clientY: y, deltaX: dx, deltaY: dy, shiftKey: (mods & 1) !== 0, ctrlKey: (mods & 2) !== 0, altKey: (mods & 4) !== 0, metaKey: (mods & 8) !== 0 });
      break;
    case KEY_KIND:
      ev = new KeyboardEvent(type, {
        bubbles,
        cancelable,
        composed: true,
        view: windowTarget,
        key: text,
        code,
        location: keyLocation(code),
        isComposing: composition !== null,
        // What the input method took for itself is not that key.
        ...(type === 'keydown' && composition !== null ? { keyCode: 229 } : undefined),
        ...(type === 'keypress' ? { keyCode: text === 'Enter' ? 13 : text.codePointAt(0), charCode: text === 'Enter' ? 13 : text.codePointAt(0) } : undefined),
        repeat: (flags & 4) !== 0,
        shiftKey: (mods & 1) !== 0,
        ctrlKey: (mods & 2) !== 0,
        altKey: (mods & 4) !== 0,
        metaKey: (mods & 8) !== 0,
      });
      break;
    case INPUT_KIND: {
      const [inputType, data] = ['', null];
      ev = new InputEvent(type, { bubbles: true, cancelable: false, composed: true, view: windowTarget, inputType, data });
      break;
    }
    case FOCUS_KIND:
      ev = new FocusEvent(type, { bubbles, cancelable: false, composed: true, view: windowTarget, relatedTarget: dx ? nodeOf(dx) : null });
      break;
    default:
      ev = new Event(type, { bubbles, cancelable });
  }
  ev._trusted = true;
  if ((flags & 8) !== 0 && ev.cancelable) ev._canceled = true;

  if (kind === FOCUS_KIND && isTextControl(target)) {
    // `change` fires when a text control loses the focus with another
    // value than it had when it got it.
    const s = stateOf(target);
    if (type === 'focus') {
      s.focusValue = target.value;
      changing = target;
    } else if (type === 'blur') {
      changing = null;
      tellChange(target);
    }
  }

  if (type === 'click') {
    const act = target.nodeType === 1 ? activationTarget(target) : null;
    const ok = target.nodeType === 1 ? fireClick(target, ev, checkpoint) : dispatch(target, ev, checkpoint);
    // What this side activated must not be activated again by the engine.
    return (ok ? 0 : 1) | (act !== null ? 2 : 0);
  }

  const ok = dispatch(target, ev, checkpoint);
  const handled = 0;
  if (type === 'pointerdown' || type === 'pointerup') lightDismiss(type, target);
  if (ok && type === 'keydown' && text === 'Escape') closeWatcher();
  return (ok ? 0 : 1) | handled;
}

// `change` of a text control with another value than it had when it got the focus.
function tellChange(target) {
  const s = stateOf(target);
  const old = s.focusValue;
  s.focusValue = undefined;
  changing = null;
  if (old === undefined || old === target.value) return;
  const change = new Event('change', { bubbles: true });
  change._trusted = true;
  dispatch(target, change, true);
}

// Enter in a field: the change it has pending, then its form is submitted.
function submitImplicitly(target) {
  const s = stateOf(target);
  if (s.focusValue !== undefined && s.focusValue !== target.value) {
    s.focusValue = target.value;
    const change = new Event('change', { bubbles: true });
    change._trusted = true;
    dispatch(target, change, true);
  }
  const form = formOwner(target);
  if (form === null) return;
  const submit = formControls(form).find((el) => (el[kLocal] === 'button' || el[kLocal] === 'input') && (el.type === 'submit' || el.type === 'image'));
  if (submit !== undefined) {
    if (!isDisabled(submit)) {
      const click = new PointerEvent('click', { bubbles: true, cancelable: true, composed: true, view: windowTarget, detail: 0 });
      click._trusted = true;
      fireClick(submit, click, true);
    }
  } else if (formControls(form).filter((el) => el[kLocal] === 'input' && TEXT_TYPES.has(el.type) && el.type !== 'range' && el.type !== 'color').length === 1) requestSubmit(form, null);
}

// An event of editing, the clipboard, dragging or the selection, from
// `krate_doc::Dispatcher::tell`. True when a listener prevented what comes next.
const later = new Set();
function userEvent(o) {
  if (o.kind === 5) {
    editedNodes(o.groups);
    editRecords(o.changes);
    return false;
  }
  const target = nodeOf(o.target);
  if (target === null) return false;
  if (o.kind === 6) {
    submitImplicitly(target);
    return false;
  }
  if (o.kind === 1) {
    // Several that wait are one.
    if (o.type === 'select') {
      queueSelect(target);
      return false;
    }
    const key = `${o.type} ${o.target}`;
    if (later.has(key)) return false;
    later.add(key);
    queueTask(() => {
      later.delete(key);
      const ev = new Event(o.type, { bubbles: o.bubbles });
      ev._trusted = true;
      dispatch(target, ev, true);
    });
    return false;
  }
  const { bubbles, cancelable } = o;
  let ev;
  let transfer = null;
  if (o.transfer !== undefined && o.transfer !== null) transfer = transferOf(o.transfer);
  if (o.kind === 2) {
    if (o.type === 'input' && isTextControl(target)) stateOf(target).dirty = true;
    ev = new InputEvent(o.type, { bubbles, cancelable, composed: true, view: windowTarget, inputType: o.inputType, data: o.data === undefined ? null : o.data, dataTransfer: transfer, isComposing: o.composing });
    if (o.ranges.length > 0) {
      ev._ranges = [];
      for (let i = 0; i < o.ranges.length; i += 4) {
        const [a, ao, b, bo] = o.ranges.slice(i, i + 4);
        ev._ranges.push(new StaticRange({ startContainer: nodeOf(a), startOffset: ao, endContainer: nodeOf(b), endOffset: bo }));
      }
    }
  } else if (o.kind === 3) ev = new ClipboardEvent(o.type, { bubbles, cancelable, composed: true, clipboardData: transfer });
  else if (o.kind === 4) {
    transfer._dragged = true;
    ev = new DragEvent(o.type, {
      bubbles,
      cancelable,
      composed: true,
      view: windowTarget,
      clientX: o.x,
      clientY: o.y,
      screenX: o.x,
      screenY: o.y,
      buttons: o.buttons,
      shiftKey: (o.mods & 1) !== 0,
      ctrlKey: (o.mods & 2) !== 0,
      altKey: (o.mods & 4) !== 0,
      metaKey: (o.mods & 8) !== 0,
      relatedTarget: nodeOf(o.related),
      dataTransfer: transfer,
    });
  } else {
    if ((o.type === 'input' || o.type === 'change') && target[kLocal] === 'input') stateOf(target).dirty = true;
    ev = new Event(o.type, { bubbles, cancelable, composed: o.type === 'input' });
    // It is not told again when the focus goes.
    if (o.type === 'change' && stateOf(target).focusValue !== undefined) stateOf(target).focusValue = target.value;
  }
  ev._trusted = true;
  return !dispatch(target, ev, o.top);
}

// An edit moved nodes: their wrappers go to the groups of the trees they are in now.
function editedNodes(groups) {
  let group = docGroup;
  for (const id of groups) {
    if (id === 0) group = docGroup;
    else if (id === -1) group = new Set();
    else regroup([id], group);
  }
}

function editRecords(changes) {
  if (moCount === 0) return;
  for (const [kind, id, a, b, c] of changes) {
    if (kind < 2) {
      const parent = wrap(a);
      if (parent === null) continue;
      const nodes = kind === 0 ? { addedNodes: [wrap(id)] } : { removedNodes: [wrap(id)] };
      moQueue(parent, moRecord('childList', parent, { ...nodes, previousSibling: wrap(b), nextSibling: wrap(c) }));
    } else {
      const node = wrap(id);
      if (node === null) continue;
      if (kind === 2) moQueue(node, moRecord('characterData', node, { oldValue: a }));
      else moQueue(node, moRecord('attributes', node, { attributeName: a, oldValue: b === undefined ? null : b }));
    }
  }
}

function isTextControl(el) {
  const tag = el[kLocal];
  return tag === 'textarea' || (tag === 'input' && TEXT_TYPES.has(el.type));
}

// Whether the host registered listeners of its own; without any, an event a
// script dispatches does not need the trip through the engine.
function hostListeners() {
  return n.hostListeners() === 1;
}
