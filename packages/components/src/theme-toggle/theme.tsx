import { Head } from '@krate/runtime';

export type Theme = 'light' | 'dark' | 'system';

export interface ThemeOptions {
  /** localStorage key of the choice. Default "theme". */
  storageKey?: string;
  /** The theme until the visitor chooses one. Default "system". */
  defaultTheme?: Theme;
}

interface ThemeEngine {
  get: () => Theme;
  set: (theme: Theme) => void;
}

/** Window event sent when the choice or the resolved theme changes. */
export const THEME_EVENT = 'krate:theme';

/**
 * The inline script that sets `data-theme` (light or dark) and
 * `data-theme-choice` (also system) on `<html>` before the first paint, and
 * follows the system setting and other tabs from then on. The text is the same
 * for the same options, so a CSP can allow it by hash instead of a nonce.
 */
export function themeScript(options: ThemeOptions = {}): string {
  const key = JSON.stringify(options.storageKey || 'theme').replace(/</g, '\\u003c');
  const first = options.defaultTheme === 'light' || options.defaultTheme === 'dark' ? options.defaultTheme : 'system';
  return (
    '(function(w,d,k,c,m){if(w.__krateTheme)return;' +
    'function get(){var s;try{s=localStorage.getItem(k)}catch(e){}return s==="light"||s==="dark"||s==="system"?s:c}' +
    'function apply(){var t=get();d.setAttribute("data-theme",t==="system"?m.matches?"dark":"light":t);d.setAttribute("data-theme-choice",t);w.dispatchEvent(new Event("' + THEME_EVENT + '"))}' +
    'w.__krateTheme={get:get,set:function(t){c=t;try{localStorage.setItem(k,t)}catch(e){}apply()}};' +
    'm.addEventListener("change",apply);w.addEventListener("storage",function(e){if(!e.key||e.key===k)apply()});apply()' +
    '})(window,document.documentElement,' + key + ',"' + first + '",matchMedia("(prefers-color-scheme: dark)"))'
  );
}

export interface ThemeScriptProps extends ThemeOptions {
  /** Nonce of the page's Content-Security-Policy. */
  nonce?: string;
}

/**
 * Puts the theme script in the page's head. `ThemeToggle` brings it along; a
 * page without a toggle renders this to follow the visitor's choice.
 */
export function ThemeScript(props: ThemeScriptProps) {
  return (
    <Head>
      <script data-krate-once="krate-theme" nonce={props.nonce} dangerouslySetInnerHTML={{ __html: themeScript({ storageKey: props.storageKey, defaultTheme: props.defaultTheme }) }} />
    </Head>
  );
}

function engine(): ThemeEngine | undefined {
  return typeof window === 'undefined' ? undefined : (window as { __krateTheme?: ThemeEngine }).__krateTheme;
}

/** The visitor's choice. "system" until the theme script has run. */
export function getTheme(): Theme {
  const e = engine();
  return e ? e.get() : 'system';
}

/** Applies and remembers a theme. Needs `ThemeScript` or `ThemeToggle` on the page. */
export function setTheme(theme: Theme): void {
  const e = engine();
  if (e) e.set(theme);
}
