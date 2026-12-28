/**
 * The dev client without the dev overlay, for an engine that has no shadow
 * DOM (the native renderer of Krate Native). The overlay's styles are only
 * safe inside a shadow root, so there is no dock, panel, command menu or
 * inspector here. What runs: the page reloads when a rebuild touched it, a
 * rebuild that changed style sheets only swaps them without a reload, and
 * build errors and uncaught runtime errors show in a plain overlay whose
 * elements are styled inline (./plain-overlay.ts). Build errors go to the
 * console too.
 */

import { parseFrames } from './native.js';
import { PlainOverlay, buildIssue, runtimeIssue, swapStylesheets } from './plain-overlay.js';
import { devConfig, routeMatches } from './util.js';

/** What the reduced client does with one `{hmr: ...}` message. */
export type ReloadAction = 'reload' | 'styles' | 'ignore';

/**
 * Decides about a message. `state.connected` remembers the first
 * `connected`: a second one means the shell restarted, so the page is stale.
 */
export function reloadAction(m: any, pathname: string, basePath: string, state: { connected: boolean }): ReloadAction {
  if (!m || typeof m !== 'object') return 'ignore';
  if (m.type === 'connected') {
    if (state.connected) return 'reload';
    state.connected = true;
    return 'ignore';
  }
  if (m.type !== 'reload') return 'ignore';
  const pages = m.pages;
  if (
    Array.isArray(pages) &&
    !pages.some((p: string) => p === '/404' || p === '/500' || routeMatches(p, pathname, basePath))
  ) {
    return 'ignore';
  }
  // Style sheets alone changed: they are swapped in the running page.
  return m.cssOnly === true ? 'styles' : 'reload';
}

/** Shows uncaught errors and unhandled rejections of the page. */
export function watchRuntimeErrors(overlay: PlainOverlay, target: Window): void {
  const onError = (e: any): void => {
    // A resource that failed to load has no error to show here.
    if (e && e.target && e.target !== target && e.error === undefined && !e.message) return;
    const where = e && e.filename ? e.filename + (e.lineno ? ':' + e.lineno + (e.colno ? ':' + e.colno : '') : '') : undefined;
    overlay.addRuntime(runtimeIssue(e && e.error !== undefined && e.error !== null ? e.error : e && e.message, 'Uncaught error', where));
  };
  const onRejection = (e: any): void => {
    overlay.addRuntime(runtimeIssue(e ? e.reason : undefined, 'Unhandled promise rejection'));
  };
  target.addEventListener('error', onError);
  target.addEventListener('unhandledrejection', onRejection);
  // What happened before this bundle loaded was buffered by the head.
  const early = (target as any).__KRATE_EARLY_ERRORS__ as any[] | undefined;
  (target as any).__KRATE_EARLY_ERRORS__ = undefined;
  for (const e of early ?? []) {
    if (e.type === 'error') onError(e);
    else if (e.type !== 'console') onRejection(e);
  }
}

/** Follows the shell's hot reload stream until the page goes away. */
export function connectReloadOnly(): void {
  const cfg = devConfig();
  if (!cfg.frames) return;
  const state = { connected: false };
  const overlay = new PlainOverlay(document);
  if (cfg.overlay) watchRuntimeErrors(overlay, window);
  const fetchText = async (url: string): Promise<string> => {
    const res = await fetch(url, { cache: 'no-store', headers: { Accept: 'text/html' } });
    if (!res.ok) throw new Error('fetch failed');
    return res.text();
  };
  const run = async (): Promise<void> => {
    const res = await fetch(cfg.frames, { cache: 'no-store' });
    if (!res.ok || !res.body) throw new Error('hmr stream unavailable');
    const reader = res.body.getReader();
    let buf: Uint8Array = new Uint8Array(0);
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      const joined = new Uint8Array(buf.length + value.length);
      joined.set(buf);
      joined.set(value, buf.length);
      const parsed = parseFrames(joined);
      buf = parsed.rest;
      for (const v of parsed.values) {
        const m = (v as { hmr?: any } | null)?.hmr;
        if (m && m.type === 'build-error') {
          const diagnostics: any[] = Array.isArray(m.diagnostics) ? m.diagnostics : [];
          for (const d of diagnostics) {
            console.error('[krate] build error: ' + (d.file ? d.file + (d.line ? ':' + d.line : '') + ': ' : '') + d.message);
          }
          if (cfg.overlay) overlay.setBuild(diagnostics.map(buildIssue));
        }
        // A rebuild that went through supersedes the errors of the last one.
        if (m && m.type === 'reload') overlay.setBuild([]);
        const action = reloadAction(m, location.pathname, cfg.basePath, state);
        if (action === 'styles') {
          swapStylesheets(document, location.href, fetchText).catch(() => location.reload());
        } else if (action === 'reload') {
          location.reload();
          return;
        }
      }
    }
  };
  const loop = (): void => {
    const again = (): void => {
      setTimeout(loop, 1000);
    };
    run().then(again, again);
  };
  loop();
}
