// @krate/runtime/server - Server-side rendering runtime
// Provides the same API as the client runtime but renders to HTML strings.

import { ATTR_ALIASES } from './htmlspec-attributes.js';
import { withBase } from './base-path.js';
import { LINK_OPTIONS, linkMarks, linkRoute } from './link.js';
import { highlight as highlightCode, trimSpace } from './highlight.js';
import { sealBoundArgs } from './action-seal.js';
import { accessDeniedStatus, getRequestContext, isDynamicUsageError, isNotFoundSignal, redirectTarget } from './request-context.js';
import { usePathname } from './navigation-server.js';
import { sha256Hex } from './sha256.js';
import { Slot } from './class-helpers.js';
import { KRATE_CONTEXT, krateWithContexts, type Context } from './context.js';
import { currentRenderScope, markErrorCaught } from './cache-scope.js';
import { encodeProp, settleThenables } from './flight-props.js';

export { getActionContext, headers, cookies, redirect } from './action-context.js';
export type { ActionContext, ActionCookies, ActionCookieOptions } from './action-context.js';
export { revalidatePath, revalidateTag, unstable_cache, unstable_noStore } from './cache.js';
export { after } from './after.js';
export { getPlatform, getCloudflareContext } from './platform.js';
export type { PlatformContext, PlatformTarget, PlatformExecutionContext, CloudflareContext, KrateCloudflareEnv } from './platform.js';
export type { AfterTask, KrateRequest, KrateRequestCookies, KrateNextURL } from './after.js';
export type { RevalidatePathType, UnstableCacheOptions } from './cache.js';
export { getRequestContext, notFound, forbidden, unauthorized } from './request-context.js';
export {
  usePathname,
  useSearchParams,
  useParams,
  useRouter,
  useSelectedLayoutSegment,
  useSelectedLayoutSegments,
  permanentRedirect,
} from './navigation-server.js';
export type { AppRouterInstance } from './navigation-server.js';
export type { RequestContext, RequestCookies } from './request-context.js';
export { resolveMetadata, renderMetadataTags, metadataHeadTags } from './metadata.js';
export { renderSitemapXML, renderRobotsTXT, renderManifestJSON } from './metadata-routes.js';
export type { MetadataRoute, SitemapEntry, RobotsFile, RobotsRule, ManifestFile } from './metadata-routes.js';
export { ImageResponse } from './og.js';
export { tableHosts } from './table-hosts.js';
export type { ImageResponseOptions } from './og.js';
export type { Metadata, ResolvingMetadata, ResolvingViewport, Viewport, MetadataSegment, MetadataModule, MetadataProps } from './metadata.js';

// Signal (server: returns initial value, no reactivity)

export function createSignal<T>(initial: T): [() => T, (v: T | ((prev: T) => T)) => void] {
  let value = initial;
  const read = () => value;
  const write = (v: T | ((prev: T) => T)) => {
    value = typeof v === "function" ? (v as (prev: T) => T)(value) : v;
  };
  return [read, write];
}

export function createEffect(_fn: () => void): () => void {
  // No-op on server - effects only run on client
  return () => {};
}

export function createMemo<T>(fn: () => T): () => T {
  let cached: T;
  let dirty = true;
  return () => {
    if (dirty) {
      cached = fn();
      dirty = false;
    }
    return cached;
  };
}

// Derived render values (krateDerived) and custom hook results (krateHook)
// have no dependencies to track on the server: each read recomputes.
const derivedGetters = new WeakSet<object>();

export function krateDerived<T>(fn: () => T, _triggers?: () => unknown): () => T {
  const read = () => fn();
  derivedGetters.add(read);
  return read;
}

export function krateHook<T>(value: T | (() => T)): () => T {
  if (typeof value === "function" && derivedGetters.has(value)) return value as () => T;
  return () => value as T;
}

// Reads a custom hook parameter that a call site passed as a derived getter.
export function krateParam<T>(value: T | (() => T)): T {
  return typeof value === "function" && derivedGetters.has(value) ? (value as () => T)() : (value as T);
}

export function onCleanup(_fn: () => void): void {
  // No-op on server
}

export function onMount(_fn: () => void): void {
  // No-op on server: onMount callbacks (DOM setup, WebGL renderers, timers) are
  // client-only. Running them during SSR would touch a DOM that doesn't exist
  // and crash.
}

// JSX Runtime (server: renders to HTML strings)

interface RawHTML { __raw: string; }
function raw(html: string): RawHTML { return { __raw: html }; }

// goComponent is the SSR bridge for Go-authored components (see the compiler's
// server-bundle esbuild plugin). A server-tier component inlines its build-time
// baked HTML when the call site was annotated with __krateGoId; otherwise (and
// always for runtime-tier) it emits a marker the Go server resolves by calling
// the Go host at request time. revalidate is the component file's cache window,
// carried in the marker so the Go server needn't look it up by name.
export function goComponent(
  name: string,
  tier: string,
  baked: Record<string, string> | null | undefined,
  props: Record<string, any> | undefined,
  revalidate = 0
): JSXNode {
  const p = props || {};
  const id = p.__krateGoId as string | undefined;
  if (tier === "server" && baked && id && Object.prototype.hasOwnProperty.call(baked, id)) {
    return raw(baked[id]);
  }
  const rest: Record<string, any> = {};
  for (const k in p) {
    if (k !== "__krateGoId" && k !== "children") rest[k] = p[k];
  }
  if (p.children != null) {
    const kids = renderToString(p.children);
    if (kids !== "") rest["children"] = kids;
  }
  return raw("<!--krate-go:" + name + ":" + (revalidate > 0 ? revalidate : 0) + ":" + base64url(JSON.stringify(rest)) + "-->");
}

function base64url(s: string): string {
  const bytes = new TextEncoder().encode(s);
  let bin = "";
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

type JSXNode = string | number | boolean | null | undefined | JSXNode[] | JSXElement | RawHTML;

interface JSXElement {
  type: string | Function | object | symbol;
  props: Record<string, any>;
  children: JSXNode[];
  /** Whether `children` holds the one value of the prop, not its array. */
  single?: boolean;
  /** The element's React key, when it has one (a client island carries it, see clientBoundary). */
  key?: string;
}

export function Fragment(_props: { children?: JSXNode }): JSXNode {
  return _props.children ?? [];
}

export function jsx(type: string | Function | object | symbol, props: Record<string, any>, key?: string): JSXElement {
  const { children, ...rest } = props ?? {};
  const childArray = Array.isArray(children)
    ? children.flat(Infinity)
    : children != null
    ? [children]
    : [];
  const el: JSXElement = { type, props: rest, children: childArray };
  if (children != null && !Array.isArray(children)) el.single = true;
  // The automatic runtime passes the key apart; createElement leaves it in props.
  const k = key ?? rest.key;
  if (k != null) el.key = String(k);
  return el;
}

export const jsxs = jsx;

// The props a component is called with. Its children are what React passes:
// absent when there are none, the value itself when there is one.
function componentProps(el: JSXElement, children: unknown = el.children): Record<string, any> {
  const list = children as unknown[];
  if (Array.isArray(list) && list.length === 0) return { ...el.props };
  return { ...el.props, children: el.single && Array.isArray(list) ? list[0] : children };
}

// HTML Rendering

const VOID_ELEMENTS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input",
  "link", "meta", "param", "source", "track", "wbr",
]);

function escapeHTML(str: string): string {
  if (!/[&<>"']/.test(str)) return str;
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function isThenable(v: unknown): v is PromiseLike<unknown> {
  return v != null && (typeof v === "object" || typeof v === "function") && typeof (v as any).then === "function";
}

function componentName(fn: Function): string {
  return (fn as any).displayName || fn.name || "anonymous";
}

function asyncInSyncRender(where: string): Error {
  return new Error(
    `${where} returned a Promise during a synchronous renderToString. Async server components ` +
      `are rendered per request by the SSR sidecar through renderToStringAsync; a synchronous ` +
      `render (for example inside goComponent children) cannot await them.`,
  );
}

function isClassComponent(fn: any): boolean {
  return typeof fn === "function" && fn.prototype && typeof fn.prototype.render === "function";
}

// React element types that are objects or symbols rather than functions. A
// package compiled for React (Radix's Slot is a forwardRef) hands these to a
// dynamic tag (`const Comp = asChild ? Slot.Root : "button"`), so the server
// renderer must run them as components instead of printing them as a tag name.
const R_ELEMENT = new Set([Symbol.for("react.element"), Symbol.for("react.transitional.element")]);
const R_FORWARD_REF = Symbol.for("react.forward_ref");
const R_MEMO = Symbol.for("react.memo");
const R_LAZY = Symbol.for("react.lazy");
const R_PROVIDER = Symbol.for("react.provider");
const R_CONTEXT = Symbol.for("react.context");
const R_CONSUMER = Symbol.for("react.consumer");
const R_FRAGMENT = Symbol.for("react.fragment");
const R_SUSPENSE = Symbol.for("react.suspense");

type ForeignContext = { _currentValue?: unknown; _context?: ForeignContext; Provider?: unknown; Consumer?: unknown };

const exoticCache = new WeakMap<object, Function>();

function describeType(type: unknown): string {
  if (typeof type === "symbol") return type.toString();
  if (type && typeof type === "object") {
    const t = type as any;
    const tag = typeof t.$$typeof === "symbol" ? t.$$typeof.toString() : undefined;
    return tag ? `an object (${tag})` : "an object";
  }
  return String(type);
}

function notRenderable(type: unknown): Error {
  return new Error(
    `Cannot render an element whose type is ${describeType(type)}. A server render can run strings, ` +
      `function and class components, and React forwardRef, memo, lazy and context types; ` +
      `pass a component or an HTML tag name instead.`,
  );
}

// isSlotType reports Radix's Slot (createSlot names it `<owner>.Slot`). Its
// own render clones React elements and cannot work on Krate's, so the server
// uses ServerSlot for it.
function isSlotType(type: any): boolean {
  return typeof type.displayName === "string" && /(^|\.)Slot$/.test(type.displayName);
}

function childElements(children: unknown[]): unknown[] {
  return children.filter((c) => c != null && c !== false && !(typeof c === "string" && c.trim() === ""));
}

function mergeSlotProps(slot: Record<string, any>, child: Record<string, any>): Record<string, any> {
  const out: Record<string, any> = { ...slot, ...child };
  for (const key of Object.keys(child)) {
    const sv = slot[key];
    const cv = child[key];
    if (/^on[A-Z]/.test(key) && typeof sv === "function" && typeof cv === "function") {
      out[key] = (...args: unknown[]) => {
        cv(...args);
        sv(...args);
      };
    } else if (key === "style" && sv && cv && typeof sv === "object" && typeof cv === "object") {
      out[key] = { ...sv, ...cv };
    } else if ((key === "className" || key === "class") && sv && cv) {
      out[key] = `${sv} ${cv}`;
    }
  }
  return out;
}

// ServerSlot is Radix's Slot for the server: it renders its single child
// element with the Slot's own props merged onto it (the child wins, class
// names join, handlers compose).
function ServerSlot(allProps: Record<string, any>): JSXNode {
  const { children, ref: _ref, ...slotProps } = allProps;
  const kids = childElements(Array.isArray(children) ? children.flat(Infinity) : children == null ? [] : [children]);
  const child = kids.length === 1 ? normalizeNode(kids[0]) : undefined;
  if (!isElement(child)) return kids as JSXNode;
  return { ...child, props: mergeSlotProps(slotProps, child.props) };
}

// toReactElement converts a React element object (made by a package's own
// React) into Krate's element shape.
function isReactElement(v: unknown): v is { type: unknown; props: Record<string, any> } {
  return v != null && typeof v === "object" && R_ELEMENT.has((v as any).$$typeof);
}

function normalizeNode(node: unknown): unknown {
  if (!isReactElement(node)) return node;
  const { children, ref: _ref, ...rest } = node.props ?? {};
  const kids = Array.isArray(children) ? children.flat(Infinity) : children != null ? [children] : [];
  const el: JSXElement = { type: node.type as JSXElement["type"], props: rest, children: kids };
  if (children != null && !Array.isArray(children)) el.single = true;
  const k = (node as any).key;
  if (k != null) el.key = String(k);
  return el;
}

function foreignContext(type: any): { ctx: ForeignContext; provider: boolean } {
  if (type.$$typeof === R_PROVIDER) return { ctx: type._context, provider: true };
  if (type.$$typeof === R_CONSUMER) return { ctx: type._context, provider: false };
  if (type._context) return { ctx: type._context, provider: false };
  return { ctx: type, provider: type.Provider === type };
}

// withContextValue renders under a foreign Provider: consumers below read the
// value while its children are resolved.
function scopedContextFn(ctx: ForeignContext, provider: boolean): Function {
  if (provider) {
    const Provider = (props: Record<string, any>) => props.children;
    (Provider as any).__krateForeignProvider = ctx;
    return Provider;
  }
  const Consumer = (props: Record<string, any>) => consumerChild(props)(ctx._currentValue);
  (Consumer as any).__krateForeignConsumer = ctx;
  return Consumer;
}

function consumerChild(props: Record<string, any>): (value: unknown) => unknown {
  const render = Array.isArray(props.children) && props.children.length === 1 ? props.children[0] : props.children;
  if (typeof render !== "function") throw new Error("A context Consumer needs a function as its child.");
  return render;
}

// ContextValues holds the foreign Provider values in scope for an async
// resolve. Sibling subtrees resolve in parallel, so the values travel with the
// walk instead of living on the context object.
type ContextValues = ReadonlyMap<ForeignContext, unknown>;

// The Krate context a component provides (`<Ctx.Provider>` or `<Ctx>`). Its own
// render makes DOM nodes, so the server renders the children under the value.
function krateContextOf(fn: any): Context<unknown> | undefined {
  return fn.__kctxOf ?? (fn.$$typeof === KRATE_CONTEXT ? fn : undefined);
}

// withKrateValues runs a component with the Krate context values in scope, which
// its use() calls read from the context.
function withKrateValues<T>(vals: ContextValues | undefined, run: () => T): T {
  const entries: [Context<unknown>, () => unknown][] = [];
  if (vals) for (const [ctx, value] of vals) if ((ctx as any).$$typeof === KRATE_CONTEXT) entries.push([ctx as unknown as Context<unknown>, () => value]);
  return entries.length > 0 ? krateWithContexts(entries, run) : run();
}

// exoticType resolves a non-string, non-function element type to something
// the renderer can run. A pending React.lazy throws its promise.
function exoticType(type: any): string | Function {
  if (typeof type === "string" || typeof type === "function") return type;
  if (type === R_FRAGMENT || type === R_SUSPENSE) return Fragment;
  if (type == null || typeof type !== "object") throw notRenderable(type);
  switch (type.$$typeof) {
    case R_MEMO:
      return exoticType(type.type);
    case R_LAZY:
      return exoticType(type._init(type._payload));
    case R_FORWARD_REF: {
      let fn = exoticCache.get(type);
      if (!fn) {
        fn = isSlotType(type) ? ServerSlot : (props: Record<string, any>) => type.render(props, props.ref ?? null);
        exoticCache.set(type, fn);
      }
      return fn;
    }
    case R_PROVIDER:
    case R_CONSUMER:
    case R_CONTEXT: {
      let fn = exoticCache.get(type);
      if (!fn) {
        const { ctx, provider } = foreignContext(type);
        fn = scopedContextFn(ctx, provider);
        exoticCache.set(type, fn);
      }
      return fn;
    }
  }
  throw notRenderable(type);
}

// runForeignProvider evaluates `run` with a foreign Provider's value in place.
function withProviderValue<T>(fn: Function, props: Record<string, any>, run: () => T): T {
  const ctx = (fn as any).__krateForeignProvider as ForeignContext | undefined;
  if (!ctx) return run();
  const prev = ctx._currentValue;
  ctx._currentValue = props.value;
  try {
    return run();
  } finally {
    ctx._currentValue = prev;
  }
}

function classFallback(type: any, instance: any, error: unknown): unknown {
  if (typeof type.getDerivedStateFromError !== "function") throw error;
  instance.state = { ...instance.state, ...type.getDerivedStateFromError(error) };
  try {
    if (typeof instance.componentDidCatch === "function") instance.componentDidCatch(error, { componentStack: "" });
  } catch {
    // A throwing componentDidCatch must not hide the original render error.
  }
  return instance.render();
}

/**
 * ServerErrorBoundary is the request-time form of a segment's error.tsx under
 * an async layout: it renders `children`, and when rendering them throws it
 * renders `<fallback error={{ name, message, digest }} />` in their place.
 * notFound(), forbidden(), unauthorized() and redirect() signals pass through.
 * The visitor sees a generic message and a digest; the real error is logged
 * with the same digest. The render's scope records the catch, so the host
 * answers 500 with no-store instead of a cacheable 200.
 */
export class ServerErrorBoundary {
  props: { fallback: any; children?: JSXNode };
  state: { error: unknown } = { error: undefined };
  constructor(props: { fallback: any; children?: JSXNode }) {
    this.props = props;
  }
  static getDerivedStateFromError(error: unknown) {
    if (isNotFoundSignal(error) || accessDeniedStatus(error) || redirectTarget(error) || isDynamicUsageError(error)) throw error;
    return { error: describeBoundaryError(error) };
  }
  render(): JSXNode {
    const err = this.state.error as { name: string; message: string; digest: string } | undefined;
    if (!err) return this.props.children as JSXNode;
    return jsx(this.props.fallback, { error: err }) as JSXNode;
  }
}

function describeBoundaryError(error: unknown) {
  const e = error as any;
  const message = (e && e.message) || String(error);
  const stack = (e && typeof e.stack === "string" && e.stack) || "";
  const digest = sha256Hex(message + "\n" + stack).slice(0, 10);
  console.error(`[krate] Error caught by an error boundary (digest ${digest}):`, error);
  markErrorCaught();
  return { name: "Error", message: "Internal Server Error", digest };
}

function renderNode(node: JSXNode): string {
  if (node == null || node === false) return "";
  if (typeof node === "string") return escapeHTML(node);
  if (isThenable(node)) throw asyncInSyncRender("A child value");
  if (typeof node === "number") return String(node);
  if (typeof node === "boolean") return "";
  if (Array.isArray(node)) return renderNodes(node);
  if (typeof node === "object" && "__raw" in node) return (node as RawHTML).__raw;
  if (isReactElement(node)) return renderElement(normalizeNode(node) as JSXElement);
  if (typeof node === "object" && "type" in node) return renderElement(node as JSXElement);
  return "";
}

function renderNodes(nodes: JSXNode[]): string {
  let html = "";
  for (let i = 0; i < nodes.length; i++) html += renderNode(nodes[i]);
  return html;
}

function isServerAction(v: any): v is { actionUrl: string } {
  return typeof v === "function" && typeof (v as any).actionUrl === "string";
}

const UNITLESS = new Set([
  "animation-iteration-count", "aspect-ratio", "border-image-outset", "border-image-slice",
  "border-image-width", "box-flex", "box-flex-group", "box-ordinal-group", "column-count",
  "columns", "flex", "flex-grow", "flex-positive", "flex-shrink", "flex-negative", "flex-order",
  "grid-area", "grid-row", "grid-row-end", "grid-row-span", "grid-row-start", "grid-column",
  "grid-column-end", "grid-column-span", "grid-column-start", "font-weight", "line-clamp",
  "line-height", "opacity", "order", "orphans", "scale", "tab-size", "widows", "z-index", "zoom",
  "fill-opacity", "flood-opacity", "stop-opacity", "stroke-dasharray", "stroke-dashoffset",
  "stroke-miterlimit", "stroke-opacity", "stroke-width",
]);

const URL_ATTRS = new Set(["href", "src", "action", "formaction", "xlink:href"]);
// eslint-disable-next-line no-control-regex
const JS_URL = /^[\u0000-\u001F ]*j[\r\n\t]*a[\r\n\t]*v[\r\n\t]*a[\r\n\t]*s[\r\n\t]*c[\r\n\t]*r[\r\n\t]*i[\r\n\t]*p[\r\n\t]*t[\r\n\t]*:/i;
const BLOCKED_URL = "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')";

function cssName(key: string): string {
  if (key.startsWith("--")) return key;
  const name = key.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
  return name.startsWith("ms-") ? "-" + name : name;
}

function styleString(value: Record<string, unknown>): string {
  const out: string[] = [];
  for (const key of Object.keys(value)) {
    const v = value[key];
    if (v == null || typeof v === "boolean" || v === "") continue;
    const prop = cssName(key);
    const bare = prop.replace(/^-(webkit|moz|ms|o)-/, "");
    const text = typeof v === "number" && v !== 0 && !prop.startsWith("--") && !UNITLESS.has(bare)
      ? v + "px"
      : String(v);
    out.push(prop + ":" + text);
  }
  return out.join(";");
}

// The endpoint of a server action. Arguments fixed with .bind() travel sealed
// in the URL (see action-seal.ts), never in the clear. An inline action's URL
// already carries its sealed captures in __krate_args.
function actionEndpoint(action: any, name: string): string {
  const bound = action.$$krateBound;
  if (!Array.isArray(bound) || bound.length === 0 || typeof action.$$krateAction !== 'string' || action.actionUrl.includes('__krate_args=')) return action.actionUrl;
  const token = sealBoundArgs(action.$$krateAction, bound, name);
  return action.actionUrl + (action.actionUrl.includes('?') ? '&' : '?') + '__krate_bound=' + encodeURIComponent(token);
}

const ATTR_START = ':A-Z_a-z\u00C0-\u00D6\u00D8-\u00F6\u00F8-\u02FF\u0370-\u037D\u037F-\u1FFF\u200C-\u200D\u2070-\u218F\u2C00-\u2FEF\u3001-\uD7FF\uF900-\uFDCF\uFDF0-\uFFFD';
const VALID_ATTRIBUTE = new RegExp('^[' + ATTR_START + '][' + ATTR_START + '.0-9\u00B7\u0300-\u036F\u203F-\u2040-]*$');

// The attribute each prop sets, "" for none. A spread can bring any name, so
// the number that is remembered has a limit.
const attributeNames = new Map<string, string>();

function attributeName(key: string): string {
  let name = attributeNames.get(key);
  if (name === undefined) {
    name = attributeNameOf(key);
    if (attributeNames.size < 1000) attributeNames.set(key, name);
  }
  return name;
}

function attributeNameOf(key: string): string {
  if (/^on[a-z]/i.test(key) || key.startsWith("__")) return "";
  if (key === "children" || key === "key" || key === "ref" || key === "dangerouslySetInnerHTML") return "";
  if (!VALID_ATTRIBUTE.test(key)) return "";
  return Object.prototype.hasOwnProperty.call(ATTR_ALIASES, key) ? ATTR_ALIASES[key] : key;
}

function setAttr(key: string, val: any): string {
  const name = attributeName(key);
  if (!name) return "";
  if (val == null || val === false) return "";
  if (val === true) return ` ${name}`;
  if (name === "action" && isServerAction(val)) {
    return ` action="${escapeHTML(actionEndpoint(val, 'action'))}" data-krate-action`;
  }
  if (name === "formaction" && isServerAction(val)) {
    return ` formaction="${escapeHTML(actionEndpoint(val, 'formAction'))}" formmethod="post" data-krate-action`;
  }
  // Client function actions run only after hydration; they have no HTML form.
  if (typeof val === "function") return "";
  if (key === "style" && typeof val === "object") {
    const css = styleString(val as Record<string, unknown>);
    return css ? ` style="${escapeHTML(css)}"` : "";
  }
  let text = String(val);
  if (URL_ATTRS.has(name.toLowerCase()) && JS_URL.test(text)) text = BLOCKED_URL;
  return ` ${name}="${escapeHTML(text)}"`;
}

export function renderToString(node: JSXNode): string {
  return renderNode(node);
}

/**
 * renderToStringAsync renders a tree that may contain async (server)
 * components. Every Promise-returning component is awaited, at any depth, and
 * sibling subtrees resolve in parallel. Errors thrown by a component (or a
 * rejected Promise) reject the returned Promise; nothing renders as "".
 *
 * <Suspense> renders its resolved children: the whole tree is awaited before
 * any HTML is produced, so there is no fallback to show.
 */
export async function renderToStringAsync(node: unknown): Promise<string> {
  const resolved = resolveNode(node);
  return renderNode(resolved instanceof Promise ? await resolved : resolved);
}

/** Where renderToStreamAsync hands the boundaries it defers. */
export interface StreamSink {
  /** A boundary rendered as its fallback; html settles with its content. */
  defer(id: string, html: Promise<string>): void;
}

// The sink travels in the context values of the render (one per request),
// under a key no Provider uses.
const STREAM_KEY = { __krateStream: true } as unknown as ForeignContext;

/**
 * renderToStreamAsync is renderToStringAsync with streamed boundaries: a
 * top-level <Suspense> whose content is still pending once the current
 * work settles renders its fallback between <!--krate:h:sN--> markers and
 * hands its content to `sink`, so the document can be sent before it.
 * Boundaries nested in a deferred one resolve with it.
 */
export async function renderToStreamAsync(node: unknown, sink: StreamSink): Promise<string> {
  const vals: ContextValues = new Map([[STREAM_KEY, { sink, next: 0 }]]);
  return renderNode(await resolveTree(node, vals));
}

// The innermost streamed boundary of a component, in the same way. A resource
// loads in the browser, so a boundary that reads one shows its fallback.
const BOUNDARY_KEY = { __krateBoundary: true } as unknown as ForeignContext;

/** Runs a component; a loading resource it reads marks `boundary`. */
function watchResources<T>(boundary: { loading: boolean } | undefined, run: () => T): T {
  if (!boundary) return run();
  const g = globalThis as { __krateSuspenseHook?: unknown };
  const outer = g.__krateSuspenseHook;
  g.__krateSuspenseHook = { current: () => null, suspend: () => void (boundary.loading = true) };
  try {
    return run();
  } finally {
    g.__krateSuspenseHook = outer;
  }
}

async function streamBoundary(props: Record<string, any>, children: unknown, vals: ContextValues): Promise<unknown> {
  const state = vals.get(STREAM_KEY) as { sink: StreamSink; next: number };
  // "ks" ids, in document order: the client adopts <!--k:ksN--> as a
  // boundary's server content; the host renames a deferred boundary's
  // markers to that form once its content is in.
  const id = "ks" + state.next++;
  const inner = new Map(vals);
  inner.delete(STREAM_KEY);
  const boundary = { loading: false };
  inner.set(BOUNDARY_KEY, boundary);
  const work = resolveTree(children, inner).then(renderNode);
  const done = await Promise.race([
    work.then(() => true, () => true),
    new Promise<boolean>((ok) => setTimeout(ok, 0, false)),
  ]);
  if (done) {
    const html = await work;
    if (!boundary.loading) return raw(`<!--k:${id}-->${html}<!--/k:${id}-->`);
  }
  const fallback = renderNode(await resolveTree(props.fallback, inner));
  if (done) return raw(`<!--k:${id}:fallback-->${fallback}<!--/k:${id}:fallback-->`);
  state.sink.defer(id, work);
  return raw(`<!--krate:h:${id}-->${fallback}<!--/krate:h:${id}-->`);
}

function isElement(v: unknown): v is JSXElement {
  return v != null && typeof v === "object" && "type" in (v as any) && "props" in (v as any) && Array.isArray((v as any).children);
}

function isJSXValue(v: unknown): boolean {
  return isElement(v) || isThenable(v) || (Array.isArray(v) && v.some(isJSXValue));
}

// resolveNode expands function components top-down into a tree of host
// elements, raw HTML and primitives, awaiting async components. Built-ins that
// render their children eagerly (marked __krateEagerChildren, e.g. Link) get
// their children and JSX-valued props resolved first, so an async component
// passed as a child still renders. What needs no awaiting is resolved at once:
// the result is a Promise only when something below the node is pending.
function resolveNode(node: unknown, vals?: ContextValues): JSXNode | Promise<JSXNode> {
  if (node == null || typeof node !== "object") {
    return isThenable(node) ? Promise.resolve(node).then((n) => resolveNode(n, vals)) : (node as JSXNode);
  }
  if (Array.isArray(node)) return resolveAll(node, vals);
  if (isThenable(node)) return Promise.resolve(node).then((n) => resolveNode(n, vals));
  if ("__raw" in (node as any)) return node as RawHTML;
  if (isReactElement(node)) node = normalizeNode(node);
  if (!isElement(node)) return node as JSXNode;
  const el = node;
  if (typeof el.type === "string") {
    const children = resolveAll(el.children, vals);
    if (children instanceof Promise) return children.then((c) => ({ type: el.type, props: el.props, children: c }) as JSXElement);
    return children === el.children ? el : ({ type: el.type, props: el.props, children } as JSXElement);
  }
  const step = expandComponent(el, vals);
  return step instanceof Promise ? step.then((s) => resolveNode(s.out, s.vals)) : resolveNode(step.out, step.vals);
}

/** resolveNode for a caller that chains on the result. */
async function resolveTree(node: unknown, vals?: ContextValues): Promise<JSXNode> {
  return resolveNode(node, vals);
}

// Resolves siblings in document order, the async ones in parallel. The same
// array comes back when no entry changed.
function resolveAll(nodes: readonly unknown[], vals?: ContextValues): JSXNode[] | Promise<JSXNode[]> {
  let out: Array<JSXNode | Promise<JSXNode>> | null = null;
  let pending = false;
  for (let i = 0; i < nodes.length; i++) {
    let v: JSXNode | Promise<JSXNode>;
    try {
      v = resolveNode(nodes[i], vals);
    } catch (e) {
      // Siblings still run, and one that rejects later stays handled.
      v = Promise.reject(e);
    }
    if (v instanceof Promise) pending = true;
    if (!out && v !== nodes[i]) out = nodes.slice(0, i) as JSXNode[];
    if (out) out.push(v);
  }
  if (!out) return nodes as JSXNode[];
  return pending ? Promise.all(out) : (out as JSXNode[]);
}

interface Expanded {
  out: unknown;
  vals?: ContextValues;
}

// expandComponent runs one component element (function, class, React exotic
// type, foreign Provider or Consumer) and returns what it rendered, with the
// context values in scope for that output. A Promise when it has to wait.
function expandComponent(node: JSXElement, vals?: ContextValues): Expanded | Promise<Expanded> {
  const { type, props, children } = node;
  let fn: any = type;
  while (typeof fn !== "function") {
    try {
      fn = exoticType(fn);
    } catch (e) {
      if (!isThenable(e)) throw e;
      return Promise.resolve(e).then(() => expandComponent(node, vals));
    }
  }
  if (fn.__krateSuspense) {
    if (vals?.has(STREAM_KEY)) return streamBoundary(props, children, vals).then((out) => ({ out, vals }));
    return { out: children, vals };
  }
  const provided = krateContextOf(fn);
  if (provided) return { out: children, vals: new Map(vals).set(provided as unknown as ForeignContext, props.value) };
  if (fn === Slot) fn = ServerSlot;
  if (fn.__krateEagerChildren) {
    return eagerProps(node, vals).then((callProps) => runComponent(fn, node, callProps, vals));
  }
  return runComponent(fn, node, componentProps(node), vals);
}

async function eagerProps(node: JSXElement, vals?: ContextValues): Promise<Record<string, any>> {
  const entries = await Promise.all(
    Object.entries(node.props).map(async ([k, v]) => [k, isJSXValue(v) ? await resolveTree(v, vals) : v] as const),
  );
  return componentProps({ ...node, props: Object.fromEntries(entries) }, await resolveTree(node.children, vals));
}

function runComponent(fn: any, node: JSXElement, callProps: Record<string, any>, vals?: ContextValues): Expanded | Promise<Expanded> {
  if (isClassComponent(fn)) {
    const instance = new fn(callProps);
    const failed = (error: unknown): Expanded => ({ out: classFallback(fn, instance, error), vals });
    try {
      const out = resolveNode(instance.render(), vals);
      return out instanceof Promise ? out.then((v) => ({ out: v, vals }), failed) : { out, vals };
    } catch (error) {
      return failed(error);
    }
  }
  if (fn.__krateForeignConsumer) {
    const ctx = fn.__krateForeignConsumer as ForeignContext;
    return { out: consumerChild(callProps)(vals?.has(ctx) ? vals.get(ctx) : ctx._currentValue), vals };
  }
  const done = (out: unknown): Expanded =>
    fn.__krateForeignProvider
      ? { out, vals: new Map(vals).set(fn.__krateForeignProvider as ForeignContext, node.props.value) }
      : { out, vals };
  // A client boundary also gets the context values in scope (slotValues).
  // A component that suspends (throws a promise, as use() does) renders
  // again once the promise settles.
  let out: unknown;
  try {
    const boundary = vals?.get(BOUNDARY_KEY) as { loading: boolean } | undefined;
    out = withKrateValues(vals, () =>
      watchResources(boundary, () => (fn.__krateClient ? fn(callProps, vals, RENDER_CALL, node.key) : fn(callProps))),
    );
  } catch (e) {
    if (!isThenable(e)) throw e;
    const again = () => runComponent(fn, node, callProps, vals);
    return Promise.resolve(e).then(again, again);
  }
  return isThenable(out) ? Promise.resolve(out).then(done) : done(out);
}

// rawTextContent renders the children of <script>/<style>: their text is raw
// text in HTML, so entity escaping would corrupt JSON-LD and inline code. The
// static compiler emits it the same way; only a sequence that could end the
// element or open a comment is neutralised.
function rawTextContent(tag: string, children: JSXNode[]): string {
  let out = "";
  for (const c of children) {
    if (typeof c === "string") out += c;
    else out += renderNode(c);
  }
  out = out.replace(tag === "script" ? /<\/(script)/gi : /<\/(style)/gi, "<\\/$1");
  return tag === "script" ? out.replace(/<!--/g, "<\\!--") : out;
}

function renderElement(el: JSXElement): string {
  const { type, props, children } = el;

  // Component
  if (typeof type !== "string" && typeof type !== "function") {
    let fn: any;
    try {
      fn = exoticType(type);
    } catch (e) {
      if (isThenable(e)) throw asyncInSyncRender("A lazy component");
      throw e;
    }
    return renderElement({ ...el, type: fn });
  }
  if (typeof type === "function") {
    const provided = krateContextOf(type);
    if (provided) return krateWithContexts([[provided, () => props.value]], () => renderNode(children));
    if ((type as unknown) === Slot) return renderElement({ ...el, type: ServerSlot as any });
    if (isClassComponent(type)) {
      const instance = new (type as any)(componentProps(el));
      try {
        return renderNode(instance.render());
      } catch (error) {
        return renderNode(classFallback(type, instance, error) as JSXNode);
      }
    }
    const result = (type as any).__krateClient
      ? (type as any)(componentProps(el), undefined, RENDER_CALL, el.key)
      : type(componentProps(el));
    if (isThenable(result)) throw asyncInSyncRender(`<${componentName(type)}>`);
    return withProviderValue(type, props, () => renderNode(result));
  }

  // HTML element
  const tag = type as string;
  if (hoistsHeadTag(tag, props)) {
    const { precedence: _precedence, ...kept } = props;
    return HEAD_OPEN + renderPlainElement({ ...el, props: kept }) + HEAD_CLOSE;
  }
  return renderPlainElement(el);
}

// Elements whose content is not part of the document body flow: a <meta> or
// <link> inside them stays where it is rendered.
const NON_HEAD_CONTEXT = new Set(["svg", "noscript", "template"]);
let nonHeadDepth = 0;

// hoistsHeadTag reports whether a <meta> or <link> rendered in a component
// belongs in the document head (React 19 metadata hoisting; the compiler does
// the same for static pages, see irtree.IsHoistableMetadata). The host moves
// the element between the head markers into <head> of the response.
function hoistsHeadTag(tag: string, props: Record<string, any>): boolean {
  if ((tag !== "meta" && tag !== "link") || nonHeadDepth > 0) return false;
  if (props.itemProp !== undefined || props.itemprop !== undefined) return false;
  if (tag === "link" && String(props.rel ?? "").toLowerCase().trim() === "stylesheet" && props.precedence === undefined) {
    return false;
  }
  return true;
}

function renderPlainElement(el: JSXElement): string {
  const { type, props, children } = el;
  const tag = type as string;
  const renderProps =
    tag === "form" && isServerAction(props.action) && props.method == null
      ? { ...props, method: "post" }
      : props;
  let attrs = "";
  for (const k of Object.keys(renderProps)) attrs += setAttr(k, (renderProps as Record<string, unknown>)[k]);

  if (VOID_ELEMENTS.has(tag)) {
    return `<${tag}${attrs}>`;
  }

  const dangerous = props.dangerouslySetInnerHTML;
  const nonHead = NON_HEAD_CONTEXT.has(tag);
  if (nonHead) nonHeadDepth++;
  let inner: string;
  try {
    inner = dangerous && typeof dangerous === "object" && typeof dangerous.__html === "string"
      ? dangerous.__html
      : tag === "script" || tag === "style"
      ? rawTextContent(tag, children)
      : renderNodes(children);
  } finally {
    if (nonHead) nonHeadDepth--;
  }
  return `<${tag}${attrs}>${inner}</${tag}>`;
}

// Streaming SSR via Suspense

// Use globalThis for boundary counter so it's shared between the unbundled
// server-renderer and esbuild-bundled page components (each gets its own copy).
export function setStreamingResolved(v: boolean) {
  (globalThis as any).__krate_streaming_resolved = v;
}
export function resetBoundaryCounter() {
  (globalThis as any).__krate_boundary_counter = 0;
}

function nextBoundaryId(): number {
  const g = globalThis as any;
  if (g.__krate_boundary_counter == null) g.__krate_boundary_counter = 0;
  return g.__krate_boundary_counter++;
}

interface SuspenseProps {
  fallback: JSXNode;
  children: JSXNode;
}

// Suspense component for streaming SSR.
// Phase 1 (resolved=false): renders fallback in a <span>, children placeholder in a <template>
// Phase 2 (resolved=true): renders just the raw children with extraction markers
export function Suspense(props: SuspenseProps): JSXNode {
  const id = nextBoundaryId();
  if ((globalThis as any).__krate_streaming_resolved) {
    // Phase 2: output resolved children wrapped in markers for extraction
    const inner = renderNode(props.children);
    return raw(`<!--suspense-resolved:${id}-->${inner}<!--/suspense-resolved:${id}-->`);
  }
  const inner = renderNode(props.children);
  const fallback = renderNode(props.fallback);
  return raw(
    `<span data-suspense="${id}">${fallback}</span>` +
    `<template data-suspense="${id}">${inner}</template>`
  );
}

(Suspense as any).__krateSuspense = true;

/**
 * lazy() in a server tree: the loader's module is imported while the page
 * renders and its component renders in place. Nothing is code-split to the
 * browser, so a server-only module can be loaded this way.
 */
export function lazy<P = Record<string, any>>(
  loader: () => Promise<{ default: (props: P) => unknown } | ((props: P) => unknown)>,
): (props: P & { children?: JSXNode }) => Promise<JSXNode> {
  let loaded: Promise<unknown> | undefined;
  return async function Lazy(props) {
    loaded ??= Promise.resolve(loader());
    const mod: any = await loaded;
    const C = typeof mod === "function" ? mod : mod?.default;
    if (typeof C !== "function") {
      throw new Error("lazy(): the loader did not resolve to a component; export it as the module's default or return it from .then()");
    }
    return jsx(C, props as Record<string, any>);
  };
}

// Client boundaries ("use client" modules inside a server tree)

// fwd is the context forwarded into the slot the component renders in; the
// render records the values in scope at each of its own slots in capture, by
// slot token (see islandcontext.go in the compiler).
type ClientRender = (
  component: unknown,
  props: Record<string, unknown>,
  childrenHTML: string | null,
  fwd?: SlotValues,
  capture?: Record<string, SlotValues>,
  ids?: string,
) => string;

type SlotValues = { k: string; v: unknown }[];

// slotValues is the ContextValues entry holding the client context forwarded
// into a server-rendered slot of a client component: nested client
// components render inside it, as they would in one React tree.
const slotValues: ForeignContext = {};

// A deferred slot is server-rendered HTML a client component receives (its
// children, a JSX prop, a server component in a children tree). It renders
// after the component, inside the context the component provides there.
//
// The server render module leaves a slot's token (an open comment marker) in
// the component's HTML where the slot goes, with no element around it, so the
// children sit directly in the component's own element as they do in React.
// In an island the HTML follows the marker and ends at a close marker
// (slotClose); the browser finds a slot the component rendered by those
// markers and adopts its nodes in place, so its props carry only the id
// (done gets null). A slot the server did not render (closed dialog content,
// a real-React island's tree) travels as HTML (done gets it).
type DeferredSlot = { token: string; id: string; node: unknown; done: (html: string | null) => void; vals?: ContextValues };

let slotSeq = 0;

function deferSlot(ctx: FlightCtx, node: unknown, done: (html: string | null, id: string) => void): string {
  slotSeq = (slotSeq + 1) % 1e9;
  const id = slotSeq.toString(36) + Math.random().toString(36).slice(2, 8);
  const token = `<!--krate-slot:${id}-->`;
  ctx.slots.push({ token, id, node, done: (html) => done(html, id), vals: ctx.vals });
  return token;
}

// slotClose is the marker that ends the HTML of the slot with this id.
const slotClose = (id: string) => `<!--/krate-slot:${id}-->`;

// mergeSlotValues layers the values a component provides at a slot over the
// ones forwarded into the component.
function mergeSlotValues(outer: SlotValues | undefined, own: SlotValues | undefined): SlotValues | undefined {
  if (!own) return outer;
  if (!outer || outer.length === 0) return own;
  const keys = new Set(own.map((e) => e.k));
  return outer.filter((e) => !keys.has(e.k)).concat(own);
}

const flightIsAction = (v: unknown): string | undefined => (isServerAction(v) ? (v as any).actionUrl : undefined);
const flightIsJSX = (v: unknown): boolean => isElement(v) || "__raw" in (v as any);

// serializeClientProp converts a prop crossing from the server to a client
// component into JSON-safe data (see flight-props.ts for the encoding). Server
// actions become references the client chunk turns back into callable
// proxies; anything JSON and the tag encoding cannot carry faithfully throws
// with the offending prop path.
function serializeClientProp(v: unknown, path: string, component: string, pkg?: string): unknown {
  if (v === undefined) return undefined;
  return encodeProp(v, path, {
    isAction: flightIsAction,
    sealBound: sealBoundArgs,
    isJSX: flightIsJSX,
    fail: (p, what, hint) =>
      pkg && what === "a function" ? packageFunctionPropError(p, component, pkg) : clientPropError(p, component, what, hint),
  });
}

// packageFunctionPropError explains a function handed to a component of a
// React package without "use client": Krate renders such components with
// Preact, like client components, so the function (often a component of the
// app, as in an MDX `components` map) cannot reach it.
function packageFunctionPropError(path: string, component: string, pkg: string): Error {
  return new Error(
    `Prop \`${path}\` passed to <${component}> from the package "${pkg}" is a function. The package has no "use client", ` +
      `but Krate renders the components of React packages in server components with Preact, like client components, ` +
      `so their props must be serializable and cannot hold functions or components of your app. ` +
      `Copy <${component}> into your project (it then renders as a server component with the functions you pass), ` +
      `or render it from a "use client" component of your own that imports those functions itself.`,
  );
}

function clientPropError(path: string, component: string, what: string, hint?: string): Error {
  return new Error(
    `Prop \`${path}\` passed to client component <${component}> is ${what}, which cannot be sent from a server ` +
      `component to the client. ` +
      (hint || "Pass serializable data (strings, numbers, booleans, null, undefined, bigint, Date, Map, Set, typed arrays, " +
        "plain objects, arrays) or a server action; move event handlers and class instances into the client component."),
  );
}

type ClientRef = { moduleId: string; exportName: string; src: string; impl: unknown; hydrate: boolean };

function clientRegistry(): Map<string, ClientRef> {
  const g = globalThis as any;
  return (g.__krateClientImpls ??= new Map<string, ClientRef>());
}

function clientRefOf(type: unknown): ClientRef | undefined {
  return typeof type === "function" ? (type as any).__krateClient : undefined;
}

// hasClientElement reports whether a children value holds a client boundary
// element reachable through host elements and arrays. Server components stop
// the walk: they render to HTML on their own.
function hasClientElement(node: unknown): boolean {
  if (node == null || typeof node !== "object") return false;
  if (Array.isArray(node)) return node.some(hasClientElement);
  if (!isElement(node)) return false;
  if (clientRefOf(node.type)) return true;
  return typeof node.type === "string" && node.children.some(hasClientElement);
}

// vals is set when server components are run while building the tree (see
// toFlight), so their output and deferred slots keep the server context.
type FlightCtx = { hydrate: boolean; component: string; slots: DeferredSlot[]; vals?: ContextValues; pkg?: string };

// isSlotValue reports whether a prop holds server-rendered JSX (an element, raw
// HTML, or an array containing either). Such a prop is a slot: it is rendered
// on the server and revived on the client like `children`.
function isSlotValue(v: unknown): boolean {
  if (Array.isArray(v)) return v.some(isSlotValue);
  return v != null && typeof v === "object" && (isElement(v) || "__raw" in (v as any));
}

// slotProp renders a JSX-valued prop. A slot without client components of its
// own travels as HTML; one with them (or any slot when tree is set) travels as
// a tree that keeps those components in the island's Preact tree.
async function slotProp(v: unknown, ctx: FlightCtx, tree: boolean): Promise<unknown> {
  if (tree || hasClientElement(v)) {
    const nested: FlightCtx = { hydrate: false, component: ctx.component, slots: ctx.slots, vals: ctx.vals };
    const out = await toFlight(v, nested);
    if (nested.hydrate) ctx.hydrate = true;
    return { __krateSlotTree: out };
  }
  const slot: Record<string, string> = { __krateSlotHTML: "" };
  slot.__krateSlotHTML = deferSlot(ctx, v, (html, id) => {
    if (html !== null) slot.__krateSlotHTML = html;
    else {
      delete slot.__krateSlotHTML;
      slot.__krateSlotRef = id;
    }
  });
  return slot;
}

// clientProps serializes the props of a client component, rendering the
// JSX-valued ones (any name, not only `children`) as slots.
async function clientProps(props: Record<string, unknown>, ctx: FlightCtx, tree: boolean): Promise<Record<string, unknown>> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(props)) {
    if (k === "key" || k === "children") continue;
    if (!isSlotValue(v)) await settleThenables(v);
    const sv = isSlotValue(v) ? await slotProp(v, ctx, tree) : serializeClientProp(v, k, ctx.component, ctx.pkg);
    if (sv !== undefined) out[k] = sv;
  }
  return out;
}

// toFlight turns the children of a client boundary into a serializable tree
// that keeps nested client components as components, so they render inside the
// parent's Preact tree and share its context (Radix Dialog.Root with its
// Trigger and Content). Everything else is host markup or server-rendered HTML.
//
// With inline set (the children of an asChild component) a server component
// at the top of a child is run here instead of becoming HTML, until a host
// element or client component comes out: Radix's Slot clones that element and
// merges its handlers, ref and ARIA props into it, as it does with the React
// element RSC hands it. Client components in its output stay in the tree.
async function toFlight(node: unknown, ctx: FlightCtx, inline = false): Promise<unknown[]> {
  if (isThenable(node)) return toFlight(await node, ctx, inline);
  if (node == null || typeof node === "boolean") return [];
  if (typeof node === "string" || typeof node === "number") return [node];
  if (Array.isArray(node)) {
    const out: unknown[] = [];
    for (const n of node) out.push(...(await toFlight(n, ctx, inline)));
    return out;
  }
  if (typeof node !== "object") return [];
  if ("__raw" in (node as any)) return [htmlSlot(ctx, node)];
  if (inline && isReactElement(node)) node = normalizeNode(node);
  if (!isElement(node)) return [];
  const { type, props, children } = node;
  if (typeof type === "string") {
    return [{ $: "e", t: type, p: await clientProps(props, ctx, true), c: await toFlight(children, ctx) }];
  }
  if (type === Link) {
    return [{ $: "e", t: "a", p: linkAttributes({ ...props, children }), c: await toFlight(children, ctx) }];
  }
  const ref = clientRefOf(type);
  if (ref) {
    if (ref.hydrate) ctx.hydrate = true;
    const nested = { ...ctx, component: ref.exportName };
    const c = await toFlight(children, nested, !!props.asChild);
    if (nested.hydrate) ctx.hydrate = true;
    if (props.asChild) warnUncloneable(ref.exportName, c);
    return [{ $: "c", m: ref.moduleId, e: ref.exportName, s: ref.src, p: await clientProps(props, nested, true), c }];
  }
  if (inline) {
    const step = await expandComponent(node, ctx.vals);
    const nested: FlightCtx = { ...ctx, vals: step.vals };
    const out = await toFlight(step.out, nested, true);
    if (nested.hydrate) ctx.hydrate = true;
    return out;
  }
  return [htmlSlot(ctx, node)];
}

// htmlSlot is a server-rendered part of a children tree: { $: "h", h: html },
// or { $: "h", r: id } once the component has rendered it into the document.
function htmlSlot(ctx: FlightCtx, node: unknown): Record<string, string> {
  const slot: Record<string, string> = { $: "h", h: "" };
  slot.h = deferSlot(ctx, node, (html, id) => {
    if (html !== null) slot.h = html;
    else {
      delete slot.h;
      slot.r = id;
    }
  });
  return slot;
}

// propsScript is the JSON script that carries a real-React island's props,
// placed just before its <krate-island>. Every "<" is escaped, so no
// "</script" or "<!--" in a value can end the script or open a comment.
function propsScript(data: unknown): string {
  return `<script type="application/json" data-krate-props>${JSON.stringify(data).replace(/</g, "\\u003c")}</script>`;
}

// ISLAND_OPEN starts the comment that opens a Preact island; ISLAND_CLOSE is
// the comment that ends it. The island's HTML sits between them with no
// element of its own, so child combinators and sibling selectors of the
// parent (space-y-*, divide-*, > :first-child) see the component's root
// nodes, as in React.
export const ISLAND_OPEN = "krate-island:";
export const ISLAND_CLOSE = "<!--/krate-island-->";

// islandOpen is the opening comment of a Preact island: its module, export,
// chunk and props as JSON. "<", ">" and "--" are escaped (they occur only in
// strings), so no value can end the comment or open another one.
function islandOpen(moduleId: string, exportName: string, src: string, props: unknown, ids: string, key?: string): string {
  const head: Record<string, unknown> = { m: moduleId, e: exportName, s: src, i: ids };
  // The React key: the router keeps a keyed island's state by key, not by
  // position, across a refresh (see island-swap.ts).
  if (key != null) head.k = key;
  head.p = props;
  const json = JSON.stringify(head)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/--/g, "-\\u002d");
  return `<!--${ISLAND_OPEN}${json}-->`;
}

// islandIdPrefix names the next island of a component in the render that is
// running: a hash of its module and export, and how many islands of that
// component came before it in this document (for a keyed island, how many
// before it had its key, and a hash of the key). useId() numbers from 0 inside
// each island, so the prefix is what keeps ids unique across the page. The
// router pairs the n-th unkeyed island of a component in the live page with
// the n-th one in the new markup, and a keyed one with the one of the same
// key, so a page that a navigation swaps in never reuses the prefix of an
// island the swap keeps.
const looseIslands = new Map<string, number>();

function fnv36(s: string): string {
  let h = 0x811C9DC5;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193) >>> 0;
  return h.toString(36).padStart(7, "0");
}

function islandIdPrefix(moduleId: string, exportName: string, key?: string): string {
  const component = moduleId + "#" + exportName;
  const scope = currentRenderScope();
  const seen = scope ? (scope.islands ??= new Map<string, number>()) : looseIslands;
  const counter = key == null ? component : component + "\u0000" + key;
  const n = seen.get(counter) ?? 0;
  seen.set(counter, n + 1);
  return fnv36(component) + "_" + (key == null ? "" : "k" + fnv36(key) + "_") + n;
}

const warnedUncloneable = new Set<string>();

// RENDER_CALL is the third argument the renderer passes when it renders a
// client boundary as a component (a registered symbol: the renderer bundles its own
// copy of this module). A call without it is user code calling an
// export of a "use client" module as a function.
const RENDER_CALL = Symbol.for("krate.render");

function clientCallError(exportName: string, name: string): Error {
  const what = exportName === "default" ? name : exportName;
  return new Error(
    `Attempted to call ${what}() from the server but ${what} is on the client. ` +
      `It is exported by a "use client" module, so a server component can render it as <${what} /> ` +
      `or pass it to a client component, but cannot call it. ` +
      `Move the function into a module without "use client" and import it from both sides.`,
  );
}

// warnUncloneable reports an asChild component whose child reached the
// client as server-rendered HTML (raw HTML, a deferred slot), which its Slot
// cannot clone or merge props into.
function warnUncloneable(component: string, tree: unknown[]): void {
  if (!tree.some((n) => n != null && typeof n === "object" && (n as any).$ === "h")) return;
  if (warnedUncloneable.has(component)) return;
  warnedUncloneable.add(component);
  console.warn(
    `[krate] <${component} asChild> received a child rendered to HTML, so it cannot merge its props and handlers ` +
      `into it. Pass a single element or a component that renders one (not raw HTML) as the child.`,
  );
}

function wrapClientNamespace(
  moduleId: string,
  exportName: string,
  src: string,
  ns: Record<string, unknown>,
  render: ClientRender,
  hydrate: boolean,
  pkg?: string,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key of Object.keys(ns)) {
    const v = ns[key];
    const isComponentName = /^[A-Z]/.test(key);
    if (isComponentName && typeof v === "function") {
      out[key] = clientBoundary(moduleId, `${exportName}.${key}`, src, v, render, hydrate, false, pkg);
    } else if (isComponentName && v && typeof v === "object" && !Array.isArray(v)) {
      out[key] = wrapClientNamespace(moduleId, `${exportName}.${key}`, src, v as Record<string, unknown>, render, hydrate, pkg);
    } else {
      out[key] = v;
    }
  }
  return out;
}

/**
 * clientBoundary wraps an export of a `"use client"` module, or a component
 * of a React package, for the server bundle of a page that renders server
 * components. The server renders the component's initial HTML (render) and,
 * when it hydrates, puts it between <!--krate-island:{...}--> (module,
 * export, chunk and serialized props) and <!--/krate-island--> with no
 * element around it; the per-module client chunk at src hydrates those nodes
 * in the browser. A real-React island (flight) gets a <krate-island> element
 * instead, preceded by a JSON script with its props, because createRoot needs
 * a container. A component without state or effects (hydrate
 * false, an icon) is plain HTML. Children are rendered on the server into the
 * component's HTML and adopted there by the browser (see DeferredSlot), or,
 * when they hold client components of their own, sent as a tree that keeps
 * those components in the same Preact tree. The children of an asChild component
 * always travel as a tree, with a server component at the top of a child run
 * to the element it renders, so the component's Slot can clone it. A
 * namespace export (Radix's Dialog) is wrapped member by member. With `flight` the children always travel as a
 * tree (a real-React island rebuilds them as elements, not HTML). pkg names
 * the package specifier of a package component (no "use client"), for errors.
 */
export function clientBoundary(
  moduleId: string,
  exportName: string,
  src: string,
  impl: unknown,
  render: ClientRender,
  hydrate = true,
  flight = false,
  pkg?: string,
): unknown {
  if (impl && typeof impl === "object" && !Array.isArray(impl)) {
    return wrapClientNamespace(moduleId, exportName, src, impl as Record<string, unknown>, render, hydrate, pkg);
  }
  if (typeof impl !== "function") return impl;
  const name = (impl as any).displayName || (impl as any).name || exportName;
  // Called by user code, the boundary fails here and now. An async function
  // would hand back a rejected promise the caller never awaits, and that
  // unhandled rejection would take the renderer process down.
  const Boundary = (props: Record<string, any>, vals?: ContextValues, from?: symbol, key?: string): Promise<unknown> => {
    if (from !== RENDER_CALL) throw clientCallError(exportName, name);
    return renderBoundary(props, vals, key);
  };
  const renderBoundary = async (props: Record<string, any>, vals?: ContextValues, elementKey?: string) => {
    // A key is not a prop (React leaves it out of props too).
    const { children, key: propKey, ...rest } = props || {};
    const key = elementKey ?? (propKey != null ? String(propKey) : undefined);
    // Taken before the first await, so islands number in render order.
    const ids = islandIdPrefix(moduleId, exportName, key);
    const slots: DeferredSlot[] = [];
    const slotCtx: FlightCtx = { hydrate: false, component: name, slots, vals, pkg };
    const data = await clientProps(rest, slotCtx, flight);
    const hasChildren = children != null && !(Array.isArray(children) && children.length === 0);
    let hydrates = hydrate || slotCtx.hydrate;
    // An asChild component clones its child, so the child travels as a tree.
    const asChild = !!rest.asChild;
    if (hasChildren && (flight || asChild || hasClientElement(children))) {
      const ctx: FlightCtx = { hydrate: false, component: exportName, slots, vals };
      data.__krateTree = await toFlight(children, ctx, asChild);
      if (ctx.hydrate) hydrates = true;
      if (asChild) warnUncloneable(exportName, data.__krateTree as unknown[]);
    } else if (hasChildren) {
      data.__krateChildren = deferSlot(slotCtx, children, (html, id) => (data.__krateChildren = html ?? { __krateSlotRef: id }));
    }
    const fwd = vals?.get(slotValues) as SlotValues | undefined;
    const capture: Record<string, SlotValues> = {};
    let html = render(impl, data, null, fwd, capture, ids);
    const rendered = await Promise.all(
      slots.map(async (s) => {
        const scope = mergeSlotValues(fwd, capture[s.token]);
        const base = s.vals ?? vals;
        const inner = scope ? new Map(base).set(slotValues, scope) : base;
        return renderNode(await resolveTree(s.node, inner));
      }),
    );
    // A slot whose token is in the render is in the document: the browser
    // adopts those nodes, so they are not sent again inside the props. An
    // island keeps the token as the slot's open marker and closes it after
    // the HTML; a component without an island needs no markers.
    const placed = slots.map((s) => html.includes(s.token));
    slots.forEach((s, i) => {
      s.done(placed[i] ? null : rendered[i]);
      html = html.split(s.token).join(hydrates ? s.token + rendered[i] + slotClose(s.id) : rendered[i]);
    });
    if (!hydrates) return raw(html);
    // A real-React island (flight) mounts with createRoot, which needs an
    // element of its own; a Preact island hydrates the nodes between its two
    // comments in place.
    if (!flight) return raw(islandOpen(moduleId, exportName, src, data, ids, key) + html + ISLAND_CLOSE);
    const keyAttr = key != null ? ` data-key="${escapeHTML(key)}"` : "";
    return raw(
      propsScript(data) +
        `<krate-island style="display:contents" data-module="${escapeHTML(moduleId)}" data-export="${escapeHTML(exportName)}"${keyAttr} ` +
        `data-src="${escapeHTML(src)}">${html}</krate-island>`,
    );
  };
  Object.defineProperty(Boundary, "name", { value: name });
  const ref: ClientRef = { moduleId, exportName, src, impl, hydrate };
  (Boundary as any).__krateClient = ref;
  // A render module reads its siblings from its own generation: see
  // __krateComp in the compiler's clientSSRSource.
  const gen = typeof render === "function" && typeof (render as any).__krateGen === "string" ? (render as any).__krateGen : "";
  clientRegistry().set(`${gen}|${moduleId}#${exportName}`, ref);
  return Boundary;
}

// Built-in Components (server stubs)

// Head - renders children into the page head. At build time the compiler
// hoists them. In a request-time render the children come out between two
// comment markers, and the host (ssr-core takeHead) moves what sits between
// them into the document <head> of the response instead of leaving it in the
// body.
export const HEAD_OPEN = "<!--krate-head-->";
export const HEAD_CLOSE = "<!--/krate-head-->";
export function Head(props: { children?: JSXNode }): JSXNode {
  return [raw(HEAD_OPEN), props.children ?? "", raw(HEAD_CLOSE)];
}

// Script and Style render the element in place with every attribute (src,
// defer, async, data-*, nonce, ...), as the static compiler does. Their
// children are raw text. `strategy` is next/script's and has no HTML meaning.
export function Script(props: Record<string, any>): JSXNode {
  const { strategy: _strategy, ...rest } = props;
  return jsx("script", rest);
}

export function Style(props: Record<string, any>): JSXNode {
  return jsx("style", props);
}

function normLinkPath(p: string): string {
  if (!p) return "";
  const s = p.startsWith("/") ? p : "/" + p;
  if (s.length > 1 && s.endsWith("/")) {
    const trimmed = s.replace(/\/+$/, "");
    return trimmed || "/";
  }
  return s;
}

function linkActiveKind(href: string, currentPath: string): "" | "exact" | "segment" {
  const trimmed = href.trim();
  if (!trimmed || trimmed.startsWith("#")) return "";
  let target = "";
  try {
    const base = currentPath.endsWith("/") ? currentPath : currentPath + "/";
    const u = new URL(trimmed, "https://krate.local" + base);
    if (u.host !== "krate.local") return "";
    target = normLinkPath(u.pathname);
  } catch {
    return "";
  }
  if (!target) return "";
  if (target === currentPath) return "exact";
  if (target !== "/" && currentPath.startsWith(target + "/")) return "segment";
  return "";
}

// linkAttributes computes the attributes of a <Link> anchor. An empty string
// stands for a boolean attribute.
function linkAttributes(props: Record<string, any>): Record<string, string> {
  const { href = "", children: _children, ...rest } = props;
  for (const option of LINK_OPTIONS) delete rest[option];
  const attrs: Record<string, string> = {};
  const route = props.basePath === false ? href : linkRoute(href);
  if (href) attrs.href = props.basePath === false ? href : withBase(route);
  Object.assign(attrs, linkMarks(props));
  if ("data-krate-link" in attrs && href && getRequestContext()) {
    const active = linkActiveKind(route, normLinkPath(usePathname()));
    if (active === "exact" && rest["aria-current"] === undefined) attrs["aria-current"] = "page";
    if (active && rest["data-krate-active"] === undefined) attrs["data-krate-active"] = active;
  }

  for (const key of ["target", "rel", "title", "id", "aria-label"]) {
    const v = rest[key];
    if (v !== undefined && v !== null) attrs[key] = String(v);
  }
  if (rest.target === "_blank" && rest.rel === undefined) attrs.rel = "noopener noreferrer";
  if (rest.className) attrs.class = String(rest.className);
  // Every other attribute reaches the anchor, so data-*, aria-*, class and
  // style that a Slot (asChild) merges onto a Link are not lost.
  for (const [key, v] of Object.entries(rest)) {
    const name = attributeName(key);
    if (!name) continue;
    if (name in attrs || v == null || v === false || typeof v === "function") continue;
    if (key === "key" || key === "ref" || key === "className" || key === "dangerouslySetInnerHTML" || /^on[a-z]/i.test(key) || key.startsWith("__")) continue;
    if (key === "style" && typeof v === "object") {
      const css = styleString(v as Record<string, unknown>);
      if (css) attrs.style = css;
      continue;
    }
    attrs[name] = v === true ? "" : String(v);
  }
  return attrs;
}

// Link - renders an <a> tag wired for SPA navigation (server renderer).
export function Link(props: {
  href?: string;
  prefetch?: boolean;
  replace?: boolean;
  scroll?: boolean;
  children?: JSXNode;
  [key: string]: any;
}): JSXNode {
  const attrs = Object.entries(linkAttributes(props)).map(([k, v]) =>
    v === "" ? k : `${k}="${escapeHTML(v)}"`,
  );
  const inner = props.children != null ? renderNode(props.children) : "";
  return raw(`<a ${attrs.join(" ")}>${inner}</a>`);
}

(Link as any).__krateEagerChildren = true;

// Image - renders an <img> tag at request time. The Go compiler lowers an <Image> whose props are
// known at build time to a responsive <picture>; a src that only exists at run time cannot be
// optimised, so it becomes a plain <img> that keeps every other prop (class, style, data-*, ...).
const IMAGE_ONLY_PROPS = new Set([
  "priority", "quality", "placeholder", "blurDataURL", "loader", "unoptimized", "fill", "layout",
  "objectFit", "objectPosition", "lazyBoundary", "lazyRoot", "onLoadingComplete", "children",
]);

export function Image(props: { src?: string; alt?: string; width?: number; height?: number; [key: string]: any }): JSXNode {
  const attrs: Record<string, string | true> = {};
  const { priority } = props;
  for (const [key, v] of Object.entries(props)) {
    if (v == null || v === false || typeof v === "function" || IMAGE_ONLY_PROPS.has(key)) continue;
    if (key === "key" || key === "ref" || key === "dangerouslySetInnerHTML" || /^on[a-z]/i.test(key) || key.startsWith("__")) continue;
    const name = attributeName(key);
    if (!name) continue;
    if (key === "style" && typeof v === "object") {
      const css = styleString(v as Record<string, unknown>);
      if (css) attrs.style = css;
      continue;
    }
    if (key === "src" && typeof v === "object" && typeof (v as any).src === "string") {
      attrs.src = (v as any).src;
      continue;
    }
    attrs[name] = v === true ? true : String(v);
  }
  if (priority) {
    if (attrs.fetchpriority === undefined) attrs.fetchpriority = "high";
  } else {
    if (attrs.loading === undefined) attrs.loading = "lazy";
    if (attrs.decoding === undefined) attrs.decoding = "async";
  }
  const out = Object.entries(attrs).map(([k, v]) => (v === true ? k : `${k}="${escapeHTML(v)}"`));
  return raw(`<img ${out.join(" ")} />`);
}

// Icon - renders an empty span placeholder (Go compiler handles SVG fetching at build time).
export function Icon(_props: { name?: string; [key: string]: any }): JSXNode {
  return raw("<span></span>");
}

// SyntaxHighlight - renders a <pre><code> block. The Go compiler highlights code it knows at build
// time; code that only exists at request time is highlighted here with the same lexers (see
// highlight.ts), when the language's tables are loaded and the text is within its limits, and is
// written as plain text otherwise.
export function SyntaxHighlight(props: { lang?: string; highlight?: string; children?: any }): JSXNode {
  const lang = props.lang || "";
  const code = props.children != null ? String(props.children) : "";
  const lines = props.highlight != null ? String(props.highlight) : undefined;
  const html = lang ? highlightCode(trimSpace(code), lang, lines) : null;
  if (html !== null) {
    const attr = lines ? ` data-highlight-lines="${escapeHTML(lines)}"` : "";
    return raw(`<pre class="chroma"${attr}><code class="language-${escapeHTML(lang)}">${html}</code></pre>`);
  }
  const cls = lang ? `chroma language-${lang}` : "chroma";
  return raw(`<pre class="chroma"><code class="${escapeHTML(cls)}">${escapeHTML(code)}</code></pre>`);
}
