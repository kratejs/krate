import './toast.css';
import '../visually-hidden/visually-hidden.css';

export interface ToastAction {
  label: string;
  /** Runs on click. The toast closes afterwards unless it calls `event.preventDefault()`. */
  onClick?: (event: MouseEvent) => void;
}

export interface ToastOptions {
  /** Reuse the id of a toast that is showing or waiting to change it in place. */
  id?: string;
  title?: string;
  description?: string;
  variant?: 'default' | 'success' | 'destructive' | 'loading';
  /**
   * Milliseconds before the toast dismisses itself; 0 keeps it until closed.
   * Default 5000, or 10000 with an `action`; a `loading` toast stays.
   */
  duration?: number;
  /** A button in the toast, such as Undo or Retry. */
  action?: ToastAction;
  /** Runs once when the toast goes away, for whatever reason. */
  onDismiss?: () => void;
}

export interface ToastHandle {
  id: string;
  dismiss: () => void;
  /** Changes the given options and starts the time again. */
  update: (options: ToastOptions | string) => void;
}

export interface ToastPromiseMessages<T> {
  loading: ToastOptions | string;
  success: ToastOptions | string | ((value: T) => ToastOptions | string);
  error: ToastOptions | string | ((error: unknown) => ToastOptions | string);
}

export interface ToastConfig {
  /** Toasts shown at once; more wait for a place. Default 3. */
  limit?: number;
  /** Accessible name of the toast region. Default "Notifications". */
  label?: string;
  /** Accessible name of the close button. Default "Close". */
  closeLabel?: string;
}

interface Entry {
  id: string;
  options: ToastOptions;
  el?: HTMLElement;
  /** Milliseconds left; 0 stays. */
  left: number;
  since: number;
  timer?: ReturnType<typeof setTimeout>;
}

const config = { limit: 3, label: 'Notifications', closeLabel: 'Close' };
let seq = 0;
let entries: Entry[] = [];
let region: HTMLElement | null = null;
let hovered = false;
let listening = false;
// Where the focus was before it moved into the region.
let returnTo: HTMLElement | null = null;

function el(tag: string, className: string, text?: string): HTMLElement {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

const clicks = new WeakMap<Element, (e: MouseEvent) => void>();

function button(className: string, text: string, onClick: (e: MouseEvent) => void): HTMLElement {
  const node = el('button', className, text) as HTMLButtonElement;
  node.type = 'button';
  clicks.set(node, onClick);
  return node;
}

/**
 * Handles the clicks in the region before the document sees them: with a modal
 * open, its script takes a click on a toast for one outside and closes it.
 */
function handleClick(e: MouseEvent): void {
  const target = e.target as Element;
  if (!region || !target.closest || !region.contains(target)) return;
  e.stopPropagation();
  const node = target.closest('button');
  const run = node && clicks.get(node);
  if (run) run(e);
}

function viewport(): HTMLElement {
  if (!region) {
    region = el('div', 'krate-toaster');
    region.setAttribute('role', 'region');
    region.tabIndex = -1;
    region.addEventListener('pointerenter', () => { hovered = true; tick(); });
    region.addEventListener('pointerleave', () => { hovered = false; tick(); });
    region.addEventListener('focusin', (e) => {
      const from = e.relatedTarget as HTMLElement | null;
      if (from && !region!.contains(from)) returnTo = from;
      tick();
    });
    region.addEventListener('focusout', () => setTimeout(tick, 0));
    for (const role of ['status', 'alert']) region.appendChild(el('div', 'krate-visually-hidden')).setAttribute('role', role);
    // An open modal makes what is around it inert, but toasts stay usable.
    new MutationObserver(() => region!.removeAttribute('inert')).observe(region, { attributes: true, attributeFilter: ['inert'] });
    region.addEventListener('keydown', (e) => {
      const node = (e.target as Element).closest('.krate-toast');
      if (e.key === 'Escape' && node) {
        e.stopPropagation();
        dismiss(node.id);
      }
    });
  }
  if (!listening) {
    listening = true;
    window.addEventListener('click', handleClick, true);
    document.addEventListener('visibilitychange', tick);
    document.addEventListener('keydown', (e) => {
      if (e.key !== 'F8' || !region || !entries.length) return;
      e.preventDefault();
      region.focus();
    });
  }
  region.setAttribute('aria-label', config.label);
  // Navigation can replace the page around the region.
  if (!region.isConnected) document.body.appendChild(region);
  return region;
}

/**
 * Screen readers announce changes of a live region that was there before, so
 * the text goes into two permanent hidden ones and not into the toast itself.
 */
function announce(options: ToastOptions): void {
  const live = viewport().querySelector(options.variant === 'destructive' ? '[role=alert]' : '[role=status]')!;
  const parts = [options.title, options.description, options.action && options.action.label + ' (F8)'];
  const line = el('p', '', parts.filter(Boolean).join('. '));
  setTimeout(() => live.appendChild(line), 100);
  setTimeout(() => line.remove(), 5000);
}

function paused(): boolean {
  return document.hidden || (!!region && (hovered || region.contains(document.activeElement)));
}

/** Stops or restarts the timers of the toasts on screen. */
function tick(): void {
  const stop = paused();
  for (const entry of entries) {
    if (!entry.el || !entry.left) continue;
    if (stop && entry.timer) {
      clearTimeout(entry.timer);
      entry.timer = undefined;
      entry.left = Math.max(1, entry.left - (Date.now() - entry.since));
    } else if (!stop && !entry.timer) {
      entry.since = Date.now();
      entry.timer = setTimeout(() => dismiss(entry.id), entry.left);
    }
  }
}

function render(entry: Entry): void {
  const { title, description, variant, duration, action } = entry.options;
  const node = entry.el || (entry.el = el('div', 'krate-toast'));
  const focused = node.contains(document.activeElement);
  node.id = entry.id;
  node.setAttribute('role', 'group');
  node.setAttribute('data-variant', variant || 'default');
  const body = el('div', 'krate-toast-body');
  const name = title || description;
  if (name) node.setAttribute('aria-label', name);
  if (title) body.appendChild(el('div', 'krate-toast-title', title));
  if (description) body.appendChild(el('div', 'krate-toast-description', description));
  const parts = [body];
  if (variant === 'loading') {
    const spinner = el('span', 'krate-toast-spinner');
    spinner.setAttribute('aria-hidden', 'true');
    parts.unshift(spinner);
  }
  if (action) {
    parts.push(button('krate-toast-action', action.label, (e) => {
      if (action.onClick) action.onClick(e);
      if (!e.defaultPrevented) dismiss(entry.id);
    }));
  }
  const close = button('krate-toast-close', '×', () => dismiss(entry.id));
  close.setAttribute('aria-label', config.closeLabel);
  parts.push(close);
  node.replaceChildren(...parts);
  if (focused) close.focus();
  if (entry.timer) clearTimeout(entry.timer);
  entry.timer = undefined;
  entry.left = duration !== undefined ? duration : variant === 'loading' ? 0 : action ? 10000 : 5000;
  announce(entry.options);
}

/** Puts waiting toasts on screen while there is room. */
function fill(): void {
  const shown = entries.filter((e) => e.el).length;
  for (const entry of entries.filter((e) => !e.el).slice(0, Math.max(0, config.limit - shown))) {
    render(entry);
    viewport().appendChild(entry.el!);
  }
  tick();
}

function dismiss(id?: string): void {
  for (const entry of entries.filter((e) => id === undefined || e.id === id)) {
    entries = entries.filter((e) => e !== entry);
    if (entry.timer) clearTimeout(entry.timer);
    const node = entry.el;
    if (node) {
      const focused = node.contains(document.activeElement);
      const next = (node.nextElementSibling || node.previousElementSibling)!.querySelector('.krate-toast-close') as HTMLElement | null;
      node.remove();
      if (focused) {
        const target = next || returnTo;
        if (target && target.isConnected) target.focus();
      }
    }
    if (entry.options.onDismiss) entry.options.onDismiss();
  }
  // A removed toast sends no pointerleave when it was the last one.
  if (!entries.some((e) => e.el)) hovered = false;
  if (entries.length) fill();
}

/**
 * Shows a toast with the same markup and styles as `<Toast>`. Client-only: it
 * throws a clear error during server rendering instead of silently doing
 * nothing.
 */
export function toast(options: ToastOptions | string): ToastHandle {
  if (typeof document === 'undefined') {
    throw new Error('toast() is client-only: call it from an event handler or onMount, not during server rendering');
  }
  const opts: ToastOptions = typeof options === 'string' ? { title: options } : options;
  const id = opts.id || 'krate-toast-' + ++seq;
  const known = entries.find((e) => e.id === id);
  if (known) {
    known.options = opts;
    if (known.el) render(known);
    tick();
  } else {
    entries.push({ id, options: opts, left: 0, since: 0 });
    fill();
  }
  return {
    id,
    dismiss: () => dismiss(id),
    update: (next) => {
      const entry = entries.find((e) => e.id === id);
      if (entry) toast({ ...entry.options, ...(typeof next === 'string' ? { title: next } : next), id });
    },
  };
}

/** Dismisses the toast with this id, or every toast. */
toast.dismiss = dismiss;

/** Changes the defaults for the toasts that follow. */
toast.configure = (options: ToastConfig): void => {
  Object.assign(config, options);
};

/**
 * Shows a loading toast that turns into the success or error toast when the
 * promise settles. Returns the promise, so its value can be awaited.
 */
toast.promise = <T>(promise: Promise<T> | (() => Promise<T>), messages: ToastPromiseMessages<T>): Promise<T> => {
  const work = typeof promise === 'function' ? promise() : promise;
  const settle = (message: unknown, variant: ToastOptions['variant'], value: unknown) => {
    const next = typeof message === 'function' ? message(value) : message;
    toast({ variant, ...(typeof next === 'string' ? { title: next } : next), id });
  };
  const loading = messages.loading;
  const { id } = toast({ variant: 'loading', ...(typeof loading === 'string' ? { title: loading } : loading) });
  work.then(
    (value) => settle(messages.success, 'success', value),
    (error) => settle(messages.error, 'destructive', error),
  );
  return work;
};
