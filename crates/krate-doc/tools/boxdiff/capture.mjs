// Reference capture: boxes, computed values and a full-page PNG from headless
// Chromium with JavaScript disabled, in the JSON shape krate-doc writes.
//
//   node capture.mjs --root <dist> --page <path.html> --viewport 1280x800 \
//     --out boxes.json [--png page.png] [--scheme light|dark] [--scale factor] [--scroll X,Y]
//
// With --scroll the viewport is scrolled there first: rectangles stay page
// coordinates (a box fixed to the viewport moves down the page with the
// scroll), and the PNG shows the viewport instead of the whole page.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { PROPS } from './props.mjs';

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.webp': 'image/webp',
  '.avif': 'image/avif',
  '.ico': 'image/x-icon',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.ttf': 'font/ttf',
  '.otf': 'font/otf',
  '.txt': 'text/plain; charset=utf-8',
  '.xml': 'application/xml',
  '.wasm': 'application/wasm',
};

// Serves one directory on a loopback port chosen by the system.
// `extraCss`, for experiments, is added to every HTML page before </head>.
export function serve(root, extraCss) {
  const base = path.resolve(root);
  const server = http.createServer((req, res) => {
    let rel;
    try {
      rel = decodeURIComponent(new URL(req.url, 'http://x').pathname);
    } catch {
      res.writeHead(400).end();
      return;
    }
    let file = path.join(base, rel);
    if (file !== base && !file.startsWith(base + path.sep)) {
      res.writeHead(403).end();
      return;
    }
    if (fs.existsSync(file) && fs.statSync(file).isDirectory()) file = path.join(file, 'index.html');
    if (!fs.existsSync(file)) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { 'content-type': MIME[path.extname(file).toLowerCase()] || 'application/octet-stream' });
    if (extraCss && file.endsWith('.html')) {
      const html = fs.readFileSync(file, 'utf8');
      const at = Math.max(html.indexOf('</head>'), 0);
      res.end(html.slice(0, at) + `<style>${extraCss}</style>` + html.slice(at));
      return;
    }
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve({ server, port: server.address().port }));
  });
}

// The URL path a dist file is served at: "docs/x/index.html" is "/docs/x/".
export function pagePath(page) {
  const p = '/' + page.replace(/^\/+/, '');
  return p.endsWith('/index.html') ? p.slice(0, -'index.html'.length) : p;
}

// Runs in the page.
export function collect(props) {
  const all = [document.documentElement, ...document.documentElement.querySelectorAll('*')];
  const index = new Map(all.map((el, i) => [el, i]));
  const sx = window.scrollX;
  const sy = window.scrollY;
  const families = new Map();
  const elements = all.map((el) => {
    const r = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    const style = {};
    for (const p of props) style[p] = cs.getPropertyValue(p);
    const fam = style['font-family'];
    if (!families.has(fam)) families.set(fam, families.size);
    style['font-family-list'] = fam;
    const cls = el.getAttribute('class');
    let text = 0;
    for (const n of el.childNodes) if (n.nodeType === 3) text += n.data.trim().length;
    return {
      tag: el.localName,
      id: el.id || '',
      class: cls ? cls.split(/\s+/).filter(Boolean) : [],
      parent: el.parentElement ? index.get(el.parentElement) : -1,
      rect: [r.x + sx, r.y + sy, r.width, r.height],
      text,
      // Inside a closed <details> (or other content-visibility: hidden
      // content) Chromium still computes styles and boxes, but shows nothing.
      skipped: el.checkVisibility ? !el.checkVisibility() && cs.display !== 'none' && r.width + r.height > 0 && !!el.closest('details:not([open]) > :not(summary)') : false,
      style,
    };
  });
  const de = document.documentElement;
  return {
    elements,
    families: [...families.keys()],
    page: { width: de.scrollWidth, height: de.scrollHeight },
    quirks: document.compatMode !== 'CSS1Compat',
  };
}

// Adds one probe per distinct font-family list and asks the browser which
// platform font it used for Latin text.
async function resolveFamilies(page, cdp, families) {
  await page.evaluate((list) => {
    const host = document.createElement('div');
    host.id = '__kd_font_probe';
    host.style.cssText = 'position:absolute;left:0;top:0;visibility:hidden';
    for (const fam of list) {
      const s = document.createElement('span');
      s.style.fontFamily = fam;
      s.textContent = 'Hamburgefonstiv 0123';
      host.appendChild(s);
    }
    document.body.appendChild(host);
  }, families);
  const { root } = await cdp.send('DOM.getDocument', { depth: 0 });
  const { nodeIds } = await cdp.send('DOM.querySelectorAll', { nodeId: root.nodeId, selector: '#__kd_font_probe > span' });
  const out = {};
  for (let i = 0; i < nodeIds.length; i++) {
    const { fonts } = await cdp.send('CSS.getPlatformFontsForNode', { nodeId: nodeIds[i] });
    fonts.sort((a, b) => b.glyphCount - a.glyphCount);
    out[families[i]] = fonts.length ? fonts[0].familyName : '';
  }
  await page.evaluate(() => document.getElementById('__kd_font_probe').remove());
  return out;
}

// Headless Chromium on Linux rounds every glyph advance to whole pixels
// unless told otherwise. The reference uses unhinted, subpixel-positioned
// text, which is what Chromium does on macOS, Windows and scaled displays and
// what the native renderer does.
export function launch() {
  // BOXDIFF_SCROLLBARS=classic shows Chromium's bars, which headless hides,
  // and gives krate-doc the same (run.mjs).
  const classic = process.env.BOXDIFF_SCROLLBARS === 'classic';
  return chromium.launch({
    args: ['--font-render-hinting=none', '--enable-font-subpixel-positioning', '--disable-lcd-text'],
    ignoreDefaultArgs: classic ? ['--hide-scrollbars'] : [],
  });
}

export async function capturePage(browser, origin, opts) {
  const { page: pagePathArg, viewport, scheme = 'light', png, scroll } = opts;
  const context = await browser.newContext({
    javaScriptEnabled: false,
    viewport,
    deviceScaleFactor: opts.scale ?? 1,
    colorScheme: scheme,
  });
  const page = await context.newPage();
  const failed = [];
  const blockedScripts = [];
  page.on('requestfailed', (r) => {
    if (r.resourceType() === 'script' && r.failure()?.errorText === 'csp') blockedScripts.push(r.url());
    else failed.push(r.url());
  });
  page.on('response', (r) => {
    if (r.status() >= 400) failed.push(`${r.status()} ${r.url()}`);
  });
  const t0 = performance.now();
  await page.goto(origin + pagePath(pagePathArg), { waitUntil: 'load' });
  // With JavaScript disabled the page runs no callbacks or promise jobs, so
  // only synchronous evaluations work: poll from here instead of awaiting.
  for (let i = 0; i < 200; i++) {
    if (await page.evaluate(() => document.fonts.status === 'loaded')) break;
    await page.waitForTimeout(25);
  }
  // Both engines are compared at the end state of finite animations.
  await page.evaluate(() => {
    for (const a of document.getAnimations()) {
      try {
        a.finish();
      } catch {
        a.cancel();
      }
    }
  });
  await page.waitForTimeout(100);
  const loadMs = performance.now() - t0;
  if (scroll) await page.evaluate(([x, y]) => window.scrollTo(x, y), scroll);
  const data = await page.evaluate(collect, PROPS);
  let screenshotError;
  if (png) {
    // A very tall page can take long on a busy machine; the boxes are still
    // worth having without the image.
    try {
      await page.screenshot({ path: png, fullPage: !scroll, animations: 'disabled', timeout: 180000 });
    } catch (e) {
      screenshotError = String(e.message || e).split('\n')[0];
    }
  }
  const cdp = await context.newCDPSession(page);
  await cdp.send('DOM.enable');
  await cdp.send('CSS.enable');
  const resolved = await resolveFamilies(page, cdp, data.families);
  for (const el of data.elements) el.style['font-family'] = resolved[el.style['font-family-list']] ?? '';
  // Chromium can block even a local script preload when scripting is disabled.
  // Keep its URL for diagnostics. Missing files and other failures still count.
  const preloads = blockedScripts.length ? await page.evaluate(() =>
    Array.from(document.querySelectorAll('link[rel~="preload"][as="script"]'), link => link.href)) : [];
  await context.close();
  const skipped = [];
  for (const url of blockedScripts) {
    if (isLocalScriptPreload(url, origin, opts.root, preloads)) skipped.push(url);
    else failed.push(url);
  }
  return {
    engine: 'chromium',
    version: browser.version(),
    page: pagePathArg,
    scale: opts.scale ?? 1,
    viewport,
    scheme,
    scroll: scroll || [0, 0],
    document: data.page,
    quirks: data.quirks,
    timing: { load_ms: Math.round(loadMs) },
    failed_requests: failed,
    blocked_script_preloads: skipped,
    screenshot_error: screenshotError,
    elements: data.elements,
  };
}

function isLocalScriptPreload(url, origin, root, preloads) {
  if (!root || !preloads.includes(url)) return false;
  try {
    const parsed = new URL(url);
    if (parsed.origin !== origin) return false;
    const base = path.resolve(root);
    const file = path.join(base, decodeURIComponent(parsed.pathname));
    return file.startsWith(base + path.sep) && fs.statSync(file).isFile();
  } catch {
    return false;
  }
}

export function parseScale(value = '1') {
  const scale = typeof value === 'string' ? Math.fround(Number(value)) : NaN;
  if (!Number.isFinite(scale) || scale <= 0) throw new Error('expected a positive finite --scale');
  return scale;
}

export function parseViewport(s) {
  const m = /^(\d+)x(\d+)$/.exec(s || '');
  if (!m) throw new Error(`bad viewport: ${s}`);
  return { width: Number(m[1]), height: Number(m[2]) };
}

// "X,Y" or nothing.
export function parseScroll(s) {
  if (!s || s === '0,0') return undefined;
  const m = /^(\d+),(\d+)$/.exec(s);
  if (!m) throw new Error(`bad scroll offset: ${s}`);
  return [Number(m[1]), Number(m[2])];
}

export function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) throw new Error(`unexpected argument: ${a}`);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith('--')) out[a.slice(2)] = true;
    else out[a.slice(2)] = argv[++i];
  }
  return out;
}

async function main() {
  const a = parseArgs(process.argv.slice(2));
  if (!a.root || !a.page || !a.out) {
    console.error('usage: capture.mjs --root <dist> --page <path.html> --viewport WxH --out boxes.json [--png page.png] [--scheme light|dark] [--scale factor] [--scroll X,Y]');
    process.exit(2);
  }
  const { server, port } = await serve(a.root, a['extra-css'] ? fs.readFileSync(a['extra-css'], 'utf8') : undefined);
  const browser = await launch();
  try {
    const result = await capturePage(browser, `http://127.0.0.1:${port}`, {
      root: a.root,
      page: a.page,
      viewport: parseViewport(a.viewport || '1280x800'),
      scale: parseScale(a.scale),
      scheme: a.scheme || 'light',
      png: a.png,
      scroll: parseScroll(a.scroll),
    });
    fs.writeFileSync(a.out, JSON.stringify(result));
    console.error(`chromium: ${result.elements.length} elements, ${result.timing.load_ms} ms`);
  } finally {
    await browser.close();
    server.close();
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
