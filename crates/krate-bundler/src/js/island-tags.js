// The <Link>, <Head> and <Image> of Preact islands (Go clientboundary.go
// boundaryLinkShim): the runtime's own tags build DOM nodes, not Preact
// elements. Link renders the anchor the router picks up.
import { h, Fragment } from "preact";

function basePath() {
  var c = globalThis.__KRATE_CFG__;
  if (!c && typeof document !== "undefined") {
    var el = document.getElementById("__krate_cfg__");
    if (el) { try { c = globalThis.__KRATE_CFG__ = JSON.parse(el.textContent || "{}"); } catch {} }
  }
  var bp = (c && c.basePath) || "";
  if (!bp || bp === "/") return "";
  return "/" + bp.replace(/^\/+|\/+$/g, "");
}
// The client router marks the link of the page it is on.
function markLink(el) {
  if (el) globalThis[Symbol.for("krate.router")]?.mark?.(el);
}
// Its own ref beside the caller's: the parts of Radix (asChild) find their
// element by it. One function per ref, so an update does not detach it.
var marked = new WeakMap();
function markWith(ref) {
  if (!ref) return markLink;
  var both = marked.get(ref);
  if (!both) {
    both = function (el) {
      markLink(el);
      if (typeof ref !== "function") { ref.current = el; return; }
      var undo = ref(el);
      if (typeof undo === "function") return undo;
    };
    marked.set(ref, both);
  }
  return both;
}
export function Link(props) {
  var href = props.href || "";
  var out = {};
  for (var k in props) {
    if (k !== "href" && k !== "prefetch" && k !== "replace" && k !== "scroll" && k !== "basePath" && k !== "children" && k !== "className") out[k] = props[k];
  }
  if (href) {
    var bp = basePath();
    var based = !bp || href === bp || href.indexOf(bp + "/") === 0;
    out.href = !based && props.basePath !== false && href.charCodeAt(0) === 47 && href.charCodeAt(1) !== 47 ? bp + href : href;
  }
  var external = props.basePath === false || /^(https?:|mailto:|tel:|#|javascript:)/.test(href) || href.indexOf("//") === 0 || props.target === "_blank" || props.download !== undefined;
  if (external) {
    out["data-krate-external"] = "";
    if (props.basePath === false) out["data-krate-no-base"] = "";
  } else {
    out["data-krate-link"] = "";
    out.ref = markWith(props.ref);
    if (props.prefetch !== false) out["data-prefetch"] = props.prefetch === "viewport" ? "viewport" : "";
    if (props.replace) out["data-krate-replace"] = "";
    if (props.scroll === false) out["data-krate-scroll"] = "false";
  }
  if (props.target === "_blank" && props.rel === undefined) out.rel = "noopener noreferrer";
  if (props.className) out.class = props.className;
  return h("a", out, props.children);
}
function headList(c, out) {
  if (c == null || typeof c === "boolean") return out;
  if (Array.isArray(c)) { for (var i = 0; i < c.length; i++) headList(c[i], out); return out; }
  if (typeof c === "object" && c.type === Fragment) return headList(c.props && c.props.children, out);
  if (typeof c === "object" && typeof c.type === "string") out.push(c);
  return out;
}
function headText(c) {
  if (c == null || typeof c === "boolean") return "";
  if (Array.isArray(c)) return c.map(headText).join("");
  if (typeof c === "object") return headText(c.props && c.props.children);
  return String(c);
}
var headKeys = { meta: ["name", "property", "http-equiv", "charset"], link: ["rel"] };
function headAttrName(a) { return a === "className" ? "class" : a === "httpEquiv" ? "http-equiv" : a; }
function headAttrs(p) {
  var out = {};
  for (var a in p) {
    if (a === "children" || a === "key" || a === "ref" || p[a] == null || p[a] === false) continue;
    out[headAttrName(a)] = p[a] === true ? "" : String(p[a]);
  }
  return out;
}
function headSame(el, attrs) {
  for (var n in attrs) if (el.getAttribute(n) !== attrs[n]) return false;
  return true;
}
function headApply(children) {
  var list = headList(children, []);
  for (var i = 0; i < list.length; i++) {
    var v = list[i], p = v.props || {};
    if (v.type === "title") { document.title = headText(p.children); continue; }
    var keys = headKeys[v.type];
    if (!keys) continue;
    var attrs = headAttrs(p);
    var found = document.head.querySelectorAll(v.type);
    var el = null;
    for (var k = 0; k < keys.length && !el; k++) {
      var key = keys[k], want = p[key];
      if (want == null || (key === "rel" && want !== "canonical")) continue;
      for (var j = 0; j < found.length; j++) if (found[j].getAttribute(key) === String(want)) { el = found[j]; break; }
    }
    // A link other than the canonical one is the same tag when every attribute
    // matches: the server render already put it in the head.
    if (!el && v.type === "link") {
      for (var m = 0; m < found.length; m++) if (headSame(found[m], attrs)) { el = found[m]; break; }
    }
    var fresh = !el;
    if (fresh) el = document.createElement(v.type);
    for (var name in attrs) el.setAttribute(name, attrs[name]);
    // Attributes first: a <link rel=preload> appended bare is warned about.
    if (fresh) document.head.appendChild(el);
  }
}
export function Head(props) {
  if (typeof document === "undefined") return h("krate-head", null, props.children);
  // Applied after the render commits. No hook, so a component that only
  // renders tags still counts as stateless.
  var children = props.children;
  Promise.resolve().then(function () { headApply(children); });
  return null;
}
export function Image(props) {
  var out = {};
  for (var k in props) {
    if (k !== "priority" && k !== "fill" && k !== "placeholder" && k !== "blurDataURL" && k !== "quality" && k !== "loader" && k !== "unoptimized" && k !== "overrideSrc") out[k] = props[k];
  }
  if (props.priority) { out.fetchpriority = "high"; if (out.loading === undefined) out.loading = "eager"; }
  else if (out.loading === undefined) out.loading = "lazy";
  if (out.decoding === undefined) out.decoding = "async";
  if (props.fill) out.style = Object.assign({ position: "absolute", inset: 0, width: "100%", height: "100%" }, props.style);
  return h("img", out);
}
