import { beforeEach, describe, expect, it } from 'vitest';
import { PlainOverlay, buildIssue, runtimeIssue, swapStylesheets } from './plain-overlay';
import { watchRuntimeErrors } from './reload-only';

const root = (): HTMLElement | null => document.querySelector('[data-krate-dev-errors]');

describe('PlainOverlay', () => {
  beforeEach(() => {
    document.head.innerHTML = '';
    document.body.innerHTML = '<main class="panel">page</main>';
  });

  it('shows build errors and takes them away when the build goes through', () => {
    const overlay = new PlainOverlay(document);
    expect(root()).toBeNull();
    overlay.setBuild([
      buildIssue({ code: 'KR1001', file: 'src/pages/index.tsx', line: 4, col: 7, message: 'Unexpected token', hint: 'close the tag', source: '  <p>' }),
    ]);
    const el = root()!;
    expect(el.textContent).toContain('Build error');
    expect(el.textContent).toContain('KR1001: Unexpected token');
    expect(el.textContent).toContain('src/pages/index.tsx:4:7');
    expect(el.textContent).toContain('close the tag');
    expect(el.querySelector('pre')!.textContent).toBe('  <p>');
    overlay.setBuild([]);
    expect(root()).toBeNull();
  });

  it('uses no class and no style sheet, so nothing leaks either way', () => {
    const overlay = new PlainOverlay(document);
    overlay.setBuild([buildIssue({ message: 'x' })]);
    const all = [root()!, ...Array.from(root()!.querySelectorAll('*'))];
    expect(all.length).toBeGreaterThan(3);
    for (const el of all) {
      expect(el.getAttribute('class')).toBeNull();
      expect(el.getAttribute('style')).not.toBe('');
    }
    expect(root()!.getAttribute('style')).toContain('all:initial');
    expect(document.querySelectorAll('style')).toHaveLength(0);
  });

  it('shows runtime errors once and lets them be dismissed', () => {
    const overlay = new PlainOverlay(document);
    const boom = new TypeError('x is not a function');
    overlay.addRuntime(runtimeIssue(boom, 'Uncaught error', 'app.js:3:1'));
    overlay.addRuntime(runtimeIssue(boom, 'Uncaught error', 'app.js:3:1'));
    expect(overlay.list()).toHaveLength(1);
    expect(root()!.textContent).toContain('Runtime error');
    expect(root()!.textContent).toContain('TypeError: x is not a function');
    overlay.setBuild([buildIssue({ message: 'broken' })]);
    expect(root()!.textContent).toContain('Build error, Runtime error');
    (root()!.querySelector('button') as HTMLButtonElement).click();
    // Dismissing drops the runtime errors; the build error comes back with
    // the next failed build.
    expect(root()).toBeNull();
    expect(overlay.list()).toHaveLength(1);
    overlay.setBuild([buildIssue({ message: 'still broken' })]);
    expect(root()!.textContent).toContain('still broken');
  });

  it('hears uncaught errors, rejections and what happened early', () => {
    const overlay = new PlainOverlay(document);
    (window as any).__KRATE_EARLY_ERRORS__ = [{ type: 'error', message: 'early failure', filename: 'a.js', lineno: 2 }];
    watchRuntimeErrors(overlay, window);
    expect(overlay.list().map((i) => i.title)).toEqual(['early failure']);
    expect(overlay.list()[0].where).toBe('a.js:2');
    window.dispatchEvent(Object.assign(new Event('error'), { error: new RangeError('too deep'), message: 'too deep' }));
    window.dispatchEvent(Object.assign(new Event('unhandledrejection'), { reason: 'rejected with a string' }));
    window.dispatchEvent(Object.assign(new Event('unhandledrejection'), { reason: undefined }));
    expect(overlay.list().map((i) => i.title)).toEqual([
      'early failure',
      'RangeError: too deep',
      'rejected with a string',
      'Unhandled promise rejection',
    ]);
  });
});

describe('swapStylesheets', () => {
  const page = (links: string[], inline = ''): string =>
    '<!doctype html><html><head>' +
    links.map((h) => `<link rel="stylesheet" href="${h}">`).join('') +
    (inline ? `<style>${inline}</style>` : '') +
    '</head><body></body></html>';
  const hrefs = (): string[] =>
    Array.from(document.querySelectorAll('link[rel~="stylesheet"]')).map((l) => new URL(l.getAttribute('href')!, 'http://krate.invalid/').pathname);

  beforeEach(() => {
    document.head.innerHTML = '<link rel="stylesheet" href="/a.css"><link rel="stylesheet" href="/old.css">';
  });

  it('asks again for a sheet that kept its name and drops one that is gone', async () => {
    await swapStylesheets(document, 'http://krate.invalid/', async () => page(['/a.css']));
    expect(hrefs()).toEqual(['/a.css']);
    const first = document.querySelector('link')!.getAttribute('href')!;
    expect(first).toMatch(/^http:\/\/krate\.invalid\/a\.css\?_krate=\d+$/);
    // A second swap does not pile up parameters.
    await swapStylesheets(document, 'http://krate.invalid/', async () => page(['/a.css']));
    expect(document.querySelector('link')!.getAttribute('href')!.match(/_krate/g)!).toHaveLength(1);
  });

  it('rejects when inline styles changed, so that the caller reloads', async () => {
    await expect(swapStylesheets(document, 'http://krate.invalid/', async () => page(['/a.css'], 'p{color:red}'))).rejects.toThrow('inline styles changed');
    expect(hrefs()).toEqual(['/a.css', '/old.css']);
  });
});
