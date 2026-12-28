import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { getTheme, setTheme, themeScript } from '../src/theme-toggle/theme';

const html = document.documentElement;
let dark = false;
let listeners: Array<() => void> = [];

function start(options = {}) {
  // eslint-disable-next-line no-eval
  (0, eval)(themeScript(options));
}

describe('theme script', () => {
  beforeEach(() => {
    localStorage.clear();
    dark = false;
    listeners = [];
    delete (window as any).__krateTheme;
    (window as any).matchMedia = () => ({ get matches() { return dark; }, addEventListener: (_: string, fn: () => void) => listeners.push(fn) });
  });
  afterEach(() => { html.removeAttribute('data-theme'); html.removeAttribute('data-theme-choice'); });

  it('follows the system until a theme is chosen, then remembers it', () => {
    start();
    expect([html.dataset.theme, html.dataset.themeChoice]).toEqual(['light', 'system']);
    dark = true;
    listeners.forEach((fn) => fn());
    expect(html.dataset.theme).toBe('dark');
    setTheme('light');
    expect([html.dataset.theme, getTheme(), localStorage.getItem('theme')]).toEqual(['light', 'light', 'light']);
  });

  it('follows another tab', () => {
    start({ storageKey: 'site' });
    localStorage.setItem('site', 'dark');
    window.dispatchEvent(new StorageEvent('storage', { key: 'site' }));
    expect(html.dataset.theme).toBe('dark');
  });

  it('ignores a stored value it does not know and uses the default', () => {
    localStorage.setItem('theme', 'purple');
    start({ defaultTheme: 'dark' });
    expect([html.dataset.theme, html.dataset.themeChoice]).toEqual(['dark', 'dark']);
  });

  it('cannot be closed by the storage key', () => {
    expect(themeScript({ storageKey: '</script><b>' })).not.toContain('</script>');
  });
});
