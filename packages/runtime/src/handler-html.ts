// HTML-level helpers of the portable server handler: baked-shell splice markers,
// title swaps, out-of-order stream scripts and the no-JS flash notice. Ports of
// internal/build/serve.go, region_stream.go and serve_flash.go.

import { escapeHTML } from "./handler-routing.js";

/** One splice marker and its nested markers. */
export interface RegionBoundary {
  openStart: number;
  openEnd: number;
  /** Start of the closing marker (end of the baked inner content). */
  fbEnd: number;
  id: string;
  kind: "suspense" | "region";
  children: RegionBoundary[];
}

export interface RegionShell {
  shell: string;
  roots: RegionBoundary[];
  all: RegionBoundary[];
  /** False when the file had no markers or a mismatched marker pair. */
  ok: boolean;
}

/** Extracts the nested marker tree of a baked shell. */
export function parseRegionShell(shell: string): RegionShell {
  const e: RegionShell = { shell, roots: [], all: [], ok: false };
  const re = /<!--(suspense|region):([^>]+?)-->/g;
  const opens: RegExpExecArray[] = [];
  let m: RegExpExecArray | null;
  while ((m = re.exec(shell)) !== null) opens.push(m);
  if (opens.length === 0) return e;
  e.ok = true;
  const stack: RegionBoundary[] = [];
  for (const o of opens) {
    const kind = o[1] as "suspense" | "region";
    const id = o[2];
    const openEnd = o.index + o[0].length;
    const rel = shell.indexOf("<!--/" + kind + ":" + id + "-->", openEnd);
    if (rel === -1) {
      e.ok = false;
      e.roots = [];
      e.all = [];
      return e;
    }
    const b: RegionBoundary = { openStart: o.index, openEnd, fbEnd: rel, id, kind, children: [] };
    while (stack.length > 0 && stack[stack.length - 1].fbEnd <= b.openStart) stack.pop();
    if (stack.length > 0) stack[stack.length - 1].children.push(b);
    else e.roots.push(b);
    stack.push(b);
    e.all.push(b);
  }
  return e;
}

/** Sibling regions only: a coarse page region or nested boundaries stay ordered. */
export function canStreamOutOfOrder(all: RegionBoundary[]): boolean {
  if (all.length === 0) return false;
  return all.every((b) => b.id !== "page" && b.children.length === 0);
}

/**
 * Region IDs in shellInfo that lie purely inside a layout the client is
 * keeping across a soft navigation (X-Krate-Keep-Layouts). Regions inside the
 * kept layout's children marker (<!--kl:ID-->...<!--/kl:ID-->), inside any
 * parallel-route slot (<!--ks:...-->), or the coarse "page" region are never
 * skipped.
 */
export function keptLayoutSkipSet(shellInfo: RegionShell, keepHeader: string): Set<string> {
  const skip = new Set<string>();
  if (!keepHeader || !shellInfo.ok || shellInfo.all.length === 0) return skip;
  const ids = keepHeader
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  if (ids.length === 0) return skip;
  const shell = shellInfo.shell;
  let keepRange: [number, number] | null = null;
  for (let i = ids.length - 1; i >= 0; i--) {
    const open = `<!--kl:${ids[i]}-->`;
    const close = `<!--/kl:${ids[i]}-->`;
    const s = shell.indexOf(open);
    if (s === -1) continue;
    const e = shell.indexOf(close, s + open.length);
    if (e === -1) continue;
    keepRange = [s, e + close.length];
    break;
  }
  if (!keepRange) return skip;
  const slotRanges: Array<[number, number]> = [];
  const slotRe = /<!--ks:([^>]+?)-->/g;
  let m: RegExpExecArray | null;
  while ((m = slotRe.exec(shell)) !== null) {
    const close = `<!--/ks:${m[1]}-->`;
    const e = shell.indexOf(close, m.index + m[0].length);
    if (e !== -1) slotRanges.push([m.index, e + close.length]);
  }
  const overlaps = (a: [number, number], b: [number, number]) => a[0] < b[1] && b[0] < a[1];
  for (const b of shellInfo.all) {
    if (b.id === "page") continue;
    const r: [number, number] = [b.openStart, b.fbEnd];
    if (overlaps(r, keepRange)) continue;
    if (slotRanges.some((sr) => overlaps(r, sr))) continue;
    skip.add(b.id);
  }
  return skip;
}

export function allSuspense(all: RegionBoundary[]): boolean {
  return all.every((b) => b.kind === "suspense");
}

/** Keeps document markup in the streamed prefix and defers page scripts to the tail. */
export function splitBodyScripts(shell: string): [string, string] {
  const lower = shell.toLowerCase();
  const body = lower.indexOf("<body");
  if (body !== -1) {
    const rel = lower.indexOf("<script", body);
    if (rel !== -1) return [shell.slice(0, rel), shell.slice(rel)];
  }
  const at = lower.lastIndexOf("</body>");
  if (at !== -1) return [shell.slice(0, at), shell.slice(at)];
  return [shell, ""];
}

/** Swaps the baked <title> content of a shell. */
export function replaceTitle(shell: string, title: string): string {
  const m = /<title[^>]*>[\s\S]*?<\/title>/i.exec(shell);
  if (!m) return shell;
  return shell.slice(0, m.index) + "<title>" + title + "</title>" + shell.slice(m.index + m[0].length);
}

function scriptJSON(v: string): string {
  return JSON.stringify(v)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/&/g, "\\u0026")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

// The client half of a streamed region's <Head>: the head is already on the
// wire, so the tags are applied by script. A same-key meta/canonical replaces
// the one in the document; scripts are recreated so they run.
const HEAD_APPLY =
  'if(tt){var d=document.createElement("textarea");d.innerHTML=tt;document.title=d.value;}' +
  'if(hd){var ht=document.createElement("template");ht.innerHTML=hd;[].slice.call(ht.content.children).forEach(function(e){' +
  'var k=e.tagName,q="";' +
  'if(k==="META"){if(e.hasAttribute("name"))q=\'meta[name="\'+e.getAttribute("name")+\'"]\';else if(e.hasAttribute("http-equiv"))q=\'meta[http-equiv="\'+e.getAttribute("http-equiv")+\'"]\';}' +
  'else if(k==="LINK"&&(e.getAttribute("rel")||"").toLowerCase()==="canonical")q=\'link[rel="canonical"]\';' +
  'if(q){try{var o=document.head.querySelector(q);if(o)o.remove();}catch(x){}}' +
  'var n=e;if(k==="SCRIPT"){n=document.createElement("script");[].slice.call(e.attributes).forEach(function(a){n.setAttribute(a.name,a.value);});n.text=e.textContent;}' +
  'document.head.appendChild(n);});}';

/**
 * Inline script that inserts one region chunk at its marker pair. head and
 * title are the region's <Head> content, applied to the document head.
 */
export function regionReplaceScript(id: string, html: string, head = "", title = ""): string {
  const payload = scriptJSON(html);
  const headPart = head || title ? "var hd=" + scriptJSON(head) + ",tt=" + scriptJSON(title) + ";" + HEAD_APPLY : "";
  return (
    "<script data-krate-stream>(function(){var id=" +
    JSON.stringify(id) +
    ";var html=" +
    payload +
    ';var kinds=["suspense:","region:"];var open=null,kind="";var w=document.createTreeWalker(document.documentElement,NodeFilter.SHOW_COMMENT,null,false);while(w.nextNode()){var v=w.currentNode.nodeValue||"";for(var i=0;i<kinds.length;i++){if(v===kinds[i]+id){open=w.currentNode;kind=kinds[i];break;}}if(open)break;}if(!open)return;var close=null,n=open.nextSibling;while(n){if(n.nodeType===8&&n.nodeValue==="/"+kind+id){close=n;break;}n=n.nextSibling;}if(!close)return;var r=document.createRange();r.setStartAfter(open);r.setEndBefore(close);r.deleteContents();var t=document.createElement("template");t.innerHTML=html;r.insertNode(t.content);' + headPart + '})();</script>'
  );
}

/** Writes a shell, replacing each marker block's inner content with its region HTML. */
export function spliceShell(shell: string, roots: RegionBoundary[], regionHTML: ReadonlyMap<string, string>, emit: (chunk: string) => void): void {
  const writeSpan = (lo: number, hi: number, children: RegionBoundary[]) => {
    let cursor = lo;
    for (const b of children) {
      emit(shell.slice(cursor, b.openEnd));
      const html = regionHTML.get(b.id);
      if (html !== undefined) emit(html);
      else if (b.kind === "suspense") writeSpan(b.openEnd, b.fbEnd, b.children);
      cursor = b.fbEnd;
    }
    emit(shell.slice(cursor, hi));
  };
  writeSpan(0, shell.length, roots);
}

// Flash state (no-JS form feedback)

export const FLASH_COOKIE = "krate_flash";

export interface FlashPayload {
  a: string;
  r: unknown;
}

// Flash cookies are sealed with AES-256-GCM through Web Crypto, which every
// target has (Workers, Vercel, Netlify, Node), so instances that share
// KRATE_FLASH_SECRET accept each other's cookies and the returned state is not
// readable from the cookie. The format matches the Go host (serve_flash.go) and
// the Node action sidecar: "f1." + base64url(iv || ciphertext || tag), a 12 byte
// random iv, "krate-flash" as associated data, key SHA-256("krate-flash-seal\0"
// + secret). The cookie is also HttpOnly: only the server ever reads it.

export const FLASH_SEAL_PREFIX = "f1.";
const FLASH_AAD = new TextEncoder().encode("krate-flash");

const flashKeys = new Map<string, Promise<CryptoKey>>();

function flashKey(secret: string): Promise<CryptoKey> {
  let key = flashKeys.get(secret);
  if (!key) {
    key = crypto.subtle
      .digest("SHA-256", new TextEncoder().encode("krate-flash-seal\0" + secret))
      .then((raw) => crypto.subtle.importKey("raw", raw, { name: "AES-GCM" }, false, ["encrypt", "decrypt"]));
    if (flashKeys.size > 8) flashKeys.clear();
    flashKeys.set(secret, key);
  }
  return key;
}

function b64urlEncodeBytes(bytes: Uint8Array): string {
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function b64urlDecodeBytes(s: string): Uint8Array | null {
  try {
    const b64 = s.replace(/=+$/, "").replace(/-/g, "+").replace(/_/g, "/");
    const bin = atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return bytes;
  } catch {
    return null;
  }
}

/** The cookie value for a flash state: the sealed JSON of {a: action, r: result}. */
export async function sealFlash(secret: string, action: string, result: unknown, iv?: Uint8Array): Promise<string> {
  const nonce = iv ?? crypto.getRandomValues(new Uint8Array(12));
  const json = new TextEncoder().encode(JSON.stringify({ a: action, r: result }));
  const body = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv: nonce as BufferSource, additionalData: FLASH_AAD as BufferSource }, await flashKey(secret), json as BufferSource));
  const out = new Uint8Array(nonce.length + body.length);
  out.set(nonce);
  out.set(body, nonce.length);
  return FLASH_SEAL_PREFIX + b64urlEncodeBytes(out);
}

/** The JSON text of a sealed flash cookie value, or null when it does not open under secret. */
export async function openFlash(secret: string, value: string): Promise<string | null> {
  if (!value.startsWith(FLASH_SEAL_PREFIX)) return null;
  const buf = b64urlDecodeBytes(value.slice(FLASH_SEAL_PREFIX.length));
  if (!buf || buf.length < 12 + 16) return null;
  try {
    const plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: buf.slice(0, 12) as BufferSource, additionalData: FLASH_AAD as BufferSource },
      await flashKey(secret),
      buf.slice(12) as BufferSource,
    );
    return new TextDecoder().decode(plain);
  } catch {
    return null;
  }
}

/** base64url of the flash JSON: what a page carries in data-krate-flash for the hydrated form. */
function flashPayloadOf(json: string): string {
  return b64urlEncodeBytes(new TextEncoder().encode(json));
}

function flashCookieValue(cookieHeader: string): string {
  for (const part of cookieHeader.split(";")) {
    const i = part.indexOf("=");
    if (i <= 0) continue;
    if (part.slice(0, i).trim() === FLASH_COOKIE) {
      let raw = part.slice(i + 1).trim();
      if (raw.startsWith('"') && raw.endsWith('"')) raw = raw.slice(1, -1);
      return raw;
    }
  }
  return "";
}

/**
 * Whether a Cookie header carries a flash cookie, signed or not. A static layer
 * uses it to serve the page uncompressed so the notice can be rendered into it;
 * only requestFlash decides whether the cookie is believed.
 */
export function hasFlashCookie(cookieHeader: string | null): boolean {
  return !!cookieHeader && flashCookieValue(cookieHeader) !== "";
}

/**
 * Decodes the flash cookie of a Cookie header. The cookie must open under
 * secret: an unsealed, tampered or foreign-key value (a sibling subdomain can
 * set cookies for this host) is never trusted. Without a secret nothing is.
 * `raw` is the payload the page carries for the hydrated form.
 */
export async function requestFlash(cookieHeader: string | null, secret: string | null): Promise<{ raw: string; payload: FlashPayload } | null> {
  if (!cookieHeader || !secret) return null;
  const value = flashCookieValue(cookieHeader);
  if (value === "") return null;
  const text = await openFlash(secret, value);
  if (text === null) return null;
  try {
    const p = JSON.parse(text) as FlashPayload;
    if (!p || typeof p.a !== "string" || p.a === "") return null;
    return { raw: flashPayloadOf(text), payload: p };
  } catch {
    return null;
  }
}

// Keys of returned state whose value is a secret (a login action that echoes the
// typed fields back): never notice text. Same pattern as serve_flash.go.
const FLASH_SECRET_KEY = /password|passwd|passphrase|passcode|^pass$|pwd|secret|token|cvc|cvv|^otp$|api[-_]?key/i;

/** The human-readable strings of an action's returned state, in a stable order. */
export function flashMessages(value: unknown): string[] {
  const out: string[] = [];
  const walk = (v: unknown, depth: number) => {
    if (depth > 3) return;
    if (typeof v === "string") {
      const s = v.trim();
      if (s !== "") out.push(s);
    } else if (Array.isArray(v)) {
      for (const x of v) walk(x, depth + 1);
    } else if (v && typeof v === "object") {
      const obj = v as Record<string, unknown>;
      for (const k of Object.keys(obj).sort()) {
        if (FLASH_SECRET_KEY.test(k)) continue;
        const x = obj[k];
        if (typeof x === "string" || Array.isArray(x) || (x && typeof x === "object")) walk(x, depth + 1);
      }
    }
  };
  walk(value, 0);
  return out;
}

function regexpQuote(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Puts the flash state into the page: a notice after the opening tag of the
 * form that produced it, or, when the page has no such form or the state has no
 * text to show, a hidden carrier at the end of the body. Either holds the
 * payload in data-krate-flash, which the hydrated form starts from (the browser
 * never reads the HttpOnly cookie). Null only for a page that can hold neither.
 */
export function injectFlashNotice(page: string, cookieValue: string, p: FlashPayload): string | null {
  const msgs = flashMessages(p.r);
  const re = new RegExp("<form\\b[^>]*?\\baction\\s*=\\s*[\"']?[^\"'\\s>]*/__krate/action/" + regexpQuote(p.a) + "[^>]*>", "i");
  const m = msgs.length > 0 ? re.exec(page) : null;
  if (!m) {
    const end = page.toLowerCase().lastIndexOf("</body");
    if (end === -1) return null;
    const carrier = '<template data-krate-action="' + escapeHTML(p.a) + '" data-krate-flash="' + escapeHTML(cookieValue) + '"></template>';
    return page.slice(0, end) + carrier + page.slice(end);
  }
  const end = m.index + m[0].length;
  let n = '<div class="krate-flash" role="alert" data-krate-action="' + escapeHTML(p.a) + '" data-krate-flash="' + escapeHTML(cookieValue) + '">';
  for (const msg of msgs) n += "<p>" + escapeHTML(msg) + "</p>";
  n += "</div>";
  return page.slice(0, end) + n + page.slice(end);
}
