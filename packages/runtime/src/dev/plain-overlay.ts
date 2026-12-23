/**
 * The error overlay and the stylesheet swap of the reduced dev client, for
 * an engine without shadow DOM (the native renderer of Krate Native).
 *
 * The full overlay keeps its styles to itself in a shadow root. Here every
 * element is styled inline and carries no class, so the page's style sheets
 * cannot restyle the overlay by a class name and the overlay adds no rule
 * that could reach the page. Inherited properties are reset on its root.
 */

/** One entry of the overlay. */
export interface PlainIssue {
  /** `build` entries go when the next build succeeds. */
  kind: 'build' | 'runtime';
  title: string;
  /** `file:line:col`, when known. */
  where?: string;
  detail?: string;
  hint?: string;
}

const ROOT_ATTR = 'data-krate-dev-errors';

const ROOT_STYLE =
  'all:initial;position:fixed;left:0;top:0;right:0;bottom:0;z-index:2147483647;display:flex;' +
  'align-items:flex-start;justify-content:center;padding:32px 16px;box-sizing:border-box;' +
  'background:rgba(10,10,14,.55);font:13px/1.5 system-ui,sans-serif;color:#ececf1;overflow:auto';
const CARD_STYLE =
  'display:block;box-sizing:border-box;width:760px;max-width:100%;background:#17171c;border:1px solid #3a3a44;' +
  'border-top:3px solid #ff6b6b;border-radius:10px;padding:16px 18px;color:#ececf1;font:13px/1.5 system-ui,sans-serif';
const HEAD_STYLE = 'display:flex;align-items:center;margin:0 0 10px;font-weight:600;font-size:14px;color:#ff8f8f';
const BUTTON_STYLE =
  'margin-left:auto;padding:3px 10px;border:1px solid #4a4a55;border-radius:6px;background:#26262d;color:#ececf1;' +
  'font:12px/1.5 system-ui,sans-serif;cursor:pointer';
const ITEM_STYLE = 'display:block;margin:0 0 12px;padding:0 0 12px;border-bottom:1px solid #2c2c34';
const TITLE_STYLE = 'display:block;font-weight:600;color:#ececf1;white-space:pre-wrap;overflow-wrap:anywhere';
const WHERE_STYLE = 'display:block;margin-top:2px;color:#9aa0ae;font:12px/1.5 ui-monospace,monospace;overflow-wrap:anywhere';
const DETAIL_STYLE =
  'display:block;margin:8px 0 0;padding:8px 10px;background:#0f0f13;border-radius:6px;color:#c9ccd6;' +
  'font:12px/1.5 ui-monospace,monospace;white-space:pre-wrap;overflow-wrap:anywhere;max-height:240px;overflow:auto';
const HINT_STYLE = 'display:block;margin-top:6px;color:#8fd0a8';

/** The text a build diagnostic becomes. */
export function buildIssue(d: any): PlainIssue {
  const file = d && typeof d.file === 'string' ? d.file : '';
  const where = file ? file + (d.line ? ':' + d.line + (d.col ? ':' + d.col : '') : '') : undefined;
  return {
    kind: 'build',
    title: (d && d.code ? d.code + ': ' : '') + String((d && d.message) || 'build error'),
    where,
    detail: d && typeof d.source === 'string' && d.source !== '' ? d.source : undefined,
    hint: d && typeof d.hint === 'string' && d.hint !== '' ? d.hint : undefined,
  };
}

/** The text an uncaught error or an unhandled rejection becomes. */
export function runtimeIssue(reason: any, fallback: string, where?: string): PlainIssue {
  const isError = reason && typeof reason === 'object' && typeof reason.message === 'string';
  const name = isError && typeof reason.name === 'string' && reason.name !== '' ? reason.name + ': ' : '';
  const title = isError ? name + reason.message : reason === undefined || reason === null ? fallback : String(reason);
  return {
    kind: 'runtime',
    title: title === '' ? fallback : title,
    where,
    detail: isError && typeof reason.stack === 'string' && reason.stack !== '' ? reason.stack : undefined,
  };
}

/** The overlay: a list of issues over the page, or nothing. */
export class PlainOverlay {
  private issues: PlainIssue[] = [];
  private root: HTMLElement | null = null;
  private dismissed = false;

  constructor(private doc: Document) {}

  /** The issues on show. */
  list(): readonly PlainIssue[] {
    return this.issues;
  }

  /** Replaces the build errors; none means the build went through. */
  setBuild(next: PlainIssue[]): void {
    this.issues = [...next, ...this.issues.filter((i) => i.kind !== 'build')];
    if (next.length > 0) this.dismissed = false;
    this.render();
  }

  /** Adds a runtime error, once. */
  addRuntime(issue: PlainIssue): void {
    if (this.issues.some((i) => i.kind === 'runtime' && i.title === issue.title && i.where === issue.where)) return;
    this.issues.push(issue);
    this.dismissed = false;
    this.render();
  }

  dismiss(): void {
    this.dismissed = true;
    this.issues = this.issues.filter((i) => i.kind === 'build');
    this.render();
  }

  private el(tag: string, style: string, text?: string): HTMLElement {
    const el = this.doc.createElement(tag);
    el.setAttribute('style', style);
    if (text !== undefined) el.textContent = text;
    return el;
  }

  private render(): void {
    if (this.root) {
      this.root.remove();
      this.root = null;
    }
    if (this.issues.length === 0 || this.dismissed) return;
    const root = this.el('div', ROOT_STYLE);
    root.setAttribute(ROOT_ATTR, '');
    root.setAttribute('role', 'alertdialog');
    root.setAttribute('aria-label', 'Krate errors');
    const card = this.el('div', CARD_STYLE);
    const build = this.issues.filter((i) => i.kind === 'build').length;
    const runtime = this.issues.length - build;
    const parts: string[] = [];
    if (build > 0) parts.push(build === 1 ? 'Build error' : build + ' build errors');
    if (runtime > 0) parts.push(runtime === 1 ? 'Runtime error' : runtime + ' runtime errors');
    const head = this.el('div', HEAD_STYLE);
    head.appendChild(this.el('span', 'display:inline', parts.join(', ')));
    const close = this.el('button', BUTTON_STYLE, 'Dismiss');
    close.setAttribute('type', 'button');
    close.addEventListener('click', () => this.dismiss());
    head.appendChild(close);
    card.appendChild(head);
    this.issues.forEach((issue, k) => {
      const item = this.el('div', k === this.issues.length - 1 ? 'display:block' : ITEM_STYLE);
      item.setAttribute('data-kind', issue.kind);
      item.appendChild(this.el('div', TITLE_STYLE, issue.title));
      if (issue.where) item.appendChild(this.el('div', WHERE_STYLE, issue.where));
      if (issue.detail) item.appendChild(this.el('pre', DETAIL_STYLE, issue.detail));
      if (issue.hint) item.appendChild(this.el('div', HINT_STYLE, issue.hint));
      card.appendChild(item);
    });
    root.appendChild(card);
    (this.doc.body || this.doc.documentElement).appendChild(root);
    this.root = root;
  }
}

/**
 * Applies a rebuild that changed style sheets only: the freshly built
 * document says which sheets the page has now. New ones are added and
 * awaited, ones that are gone are removed, and one that kept its name is
 * fetched again. Rejects when the inline styles changed or a sheet failed:
 * the caller reloads then.
 */
export async function swapStylesheets(doc: Document, href: string, fetchText: (url: string) => Promise<string>): Promise<void> {
  const next = new DOMParser().parseFromString(await fetchText(href), 'text/html');
  const inline = (d: Document): string =>
    Array.from(d.querySelectorAll('style'))
      .map((el) => el.textContent || '')
      .join('\u0000');
  if (inline(next) !== inline(doc)) throw new Error('inline styles changed');
  const abs = (h: string): string => {
    const u = new URL(h, href);
    u.searchParams.delete('_krate');
    return u.href;
  };
  const sheets = (d: Document): HTMLLinkElement[] => Array.from(d.querySelectorAll('link[rel~="stylesheet"]')) as HTMLLinkElement[];
  const want = sheets(next).map((l) => abs(l.getAttribute('href') || ''));
  const current = sheets(doc);
  const have = new Set(current.map((l) => abs(l.getAttribute('href') || '')));
  const loads: Promise<void>[] = [];
  for (const h of want) {
    if (have.has(h)) continue;
    const link = doc.createElement('link');
    link.rel = 'stylesheet';
    link.href = h;
    loads.push(
      new Promise<void>((resolve, reject) => {
        link.onload = () => resolve();
        link.onerror = () => reject(new Error('stylesheet failed'));
      }),
    );
    doc.head.appendChild(link);
  }
  await Promise.all(loads);
  const keep = new Set(want);
  const stamp = String(Date.now());
  for (const l of current) {
    const h = abs(l.getAttribute('href') || '');
    if (!keep.has(h)) {
      l.remove();
      continue;
    }
    // The same name with new content: asked for again.
    const u = new URL(h);
    u.searchParams.set('_krate', stamp);
    l.href = u.href;
  }
}
