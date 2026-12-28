import './theme-toggle.css';
import '../visually-hidden/visually-hidden.css';
import { createSignal, onCleanup, onMount } from '@krate/runtime';
import { useId } from 'react';
import type { NativeDivProps } from '../native';
import { getTheme, setTheme, THEME_EVENT, ThemeScript, type Theme, type ThemeScriptProps } from './theme';

export { getTheme, setTheme, themeScript, ThemeScript } from './theme';
export type { Theme, ThemeOptions, ThemeScriptProps } from './theme';

/** Other attributes and events go on the root element. */
export interface ThemeToggleProps extends ThemeScriptProps, Omit<NativeDivProps, 'nonce'> {
  /** Three choices side by side, or one button that goes to the next. Default "segmented". */
  variant?: 'segmented' | 'button';
  /** Accessible name. Default "Theme". */
  label?: string;
  /** Names of the choices, for translation. */
  labels?: { light?: string; dark?: string; system?: string };
}

const THEMES: Theme[] = ['light', 'dark', 'system'];

function ThemeIcon(props: { theme: Theme }) {
  return (
    <svg class="krate-theme-icon" data-icon={props.theme} width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      {props.theme === 'light' ? (
        <path d="M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM12 3v1M12 20v1M3 12h1M20 12h1M5.6 5.6l.8.8M17.6 17.6l.8.8M18.4 5.6l-.8.8M6.4 17.6l-.8.8" />
      ) : props.theme === 'dark' ? (
        <path d="M20 14.6A8.3 8.3 0 1 1 9.4 4a6.6 6.6 0 0 0 10.6 10.6Z" />
      ) : (
        <path d="M4 5h16v11H4zM9 20h6M12 16v4" />
      )}
    </svg>
  );
}

/**
 * Light, dark or the system's theme. Remembers the choice, applies it before
 * the first paint and stays in step with the system and other tabs. Hidden
 * without JavaScript, where it could do nothing.
 */
export function ThemeToggle(props: ThemeToggleProps) {
  const { variant, label, labels, storageKey, defaultTheme, nonce, class: cls, className, ...rest } = props;
  const name = useId();
  const title = label || 'Theme';
  const names = { light: (labels && labels.light) || 'Light', dark: (labels && labels.dark) || 'Dark', system: (labels && labels.system) || 'System' };
  const [current, setCurrent] = createSignal<Theme | null>(null);
  const [status, setStatus] = createSignal('');

  function choice(): Theme {
    return current() || defaultTheme || 'system';
  }

  onMount(() => {
    const sync = () => setCurrent(getTheme());
    sync();
    window.addEventListener(THEME_EVENT, sync);
    onCleanup(() => window.removeEventListener(THEME_EVENT, sync));
  });

  function next() {
    const theme = THEMES[(THEMES.indexOf(choice()) + 1) % THEMES.length];
    setTheme(theme);
    setStatus(names[theme]);
  }

  return (
    <div {...rest} class={"krate-theme-toggle" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-variant={variant || "segmented"}>
      <ThemeScript storageKey={storageKey} defaultTheme={defaultTheme} nonce={nonce} />
      {variant === "button" ? (
        <button class="krate-theme-button" type="button" aria-label={title + ": " + names[choice()]} title={title} onClick={next}>
          <ThemeIcon theme="light" />
          <ThemeIcon theme="dark" />
          <ThemeIcon theme="system" />
        </button>
      ) : (
        <div class="krate-theme-options" role="radiogroup" aria-label={title}>
          {THEMES.map((theme) => (
            <label class="krate-theme-option" data-theme-value={theme} title={names[theme]}>
              <input class="krate-theme-input" type="radio" name={name} value={theme} aria-label={names[theme]} checked={choice() === theme} onChange={() => setTheme(theme)} />
              <ThemeIcon theme={theme} />
            </label>
          ))}
        </div>
      )}
      {variant === "button" ? <span class="krate-visually-hidden" role="status">{status()}</span> : null}
    </div>
  );
}
