import { createContext, createEffect, createSignal, onCleanup, onMount, Slot } from '@krate/runtime';
import { composeRefs, type PartProps } from '../foundation/core';
import { ToastClose, type ToastProps } from './toast';

export type SwipeDirection = 'right' | 'left' | 'up' | 'down';

interface ToastProviderContextValue {
  duration: number;
  label: string;
  swipeDirection: SwipeDirection;
  swipeThreshold: number;
  viewportRef: { current: HTMLElement | null };
}

const ToastProviderCtx = createContext<ToastProviderContextValue | null>(null);

export interface ToastProviderProps {
  /** Default time in ms before a toast auto-dismisses. Defaults to 5000. */
  duration?: number;
  /** Accessible label for notifications. Defaults to "Notification". */
  label?: string;
  /** Direction of pointer swipe that closes a toast. Defaults to "right". */
  swipeDirection?: SwipeDirection;
  /** Distance in pixels before a swipe closes the toast. Defaults to 50. */
  swipeThreshold?: number;
  children?: any;
}

export function ToastProvider(props: ToastProviderProps) {
  const viewportRef = { current: null as HTMLElement | null };
  const ctx: ToastProviderContextValue = {
    duration: props.duration ?? 5000,
    label: props.label ?? 'Notification',
    swipeDirection: props.swipeDirection ?? 'right',
    swipeThreshold: props.swipeThreshold ?? 50,
    viewportRef,
  };
  return <ToastProviderCtx.Provider value={ctx}>{props.children}</ToastProviderCtx.Provider>;
}

export interface ToastViewportProps extends PartProps {
  /** Keyboard shortcut to focus the toast viewport. Defaults to ["F8"]. */
  hotkey?: string[];
  /** Accessible label for the notifications region. */
  label?: string;
}

export function ToastViewport(props: ToastViewportProps) {
  const provider = ToastProviderCtx.use();
  const { asChild, hotkey = ['F8'], label, class: cls, className, ref, children, ...rest } = props;
  let el: HTMLElement | null = null;

  onMount(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (hotkey.every((k) => (k === 'altKey' ? e.altKey : k === 'ctrlKey' ? e.ctrlKey : k === 'metaKey' ? e.metaKey : e.key === k))) {
        el?.focus();
      }
    }
    document.addEventListener('keydown', onKeyDown);
    onCleanup(() => document.removeEventListener('keydown', onKeyDown));
  });

  const mergedRef = composeRefs(ref, (node: Element | null) => {
    el = node as HTMLElement | null;
    if (provider) provider.viewportRef.current = el;
  });
  const fullClass = "krate-toast-viewport" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const regionLabel = label || `${provider?.label || 'Notifications'} (${hotkey.join('+')})`;
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    role: 'region',
    'aria-label': regionLabel,
    tabIndex: -1,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <ol {...attrs}>{children}</ol>;
}

export function SignalToast(props: ToastProps) {
  const provider = ToastProviderCtx.use();
  const [local, setLocal] = createSignal(props.defaultOpen !== false);
  const [swipeState, setSwipeState] = createSignal<'start' | 'move' | 'end' | 'cancel' | undefined>(undefined);
  const swipeDir = provider?.swipeDirection ?? 'right';
  const threshold = provider?.swipeThreshold ?? 50;
  const duration = props.duration ?? provider?.duration ?? 0;
  let el: HTMLElement | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let remaining = duration;
  let startedAt = 0;
  let paused = false;
  let swipeStart: { id: number; x: number; y: number } | null = null;

  function visible() {
    return props.open === undefined ? local() : props.open;
  }

  function close() {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
    if (props.open === undefined) setLocal(false);
    props.onOpenChange?.(false);
  }

  function startTimer(ms: number) {
    if (ms <= 0 || !visible()) return;
    if (timer !== undefined) clearTimeout(timer);
    startedAt = Date.now();
    remaining = ms;
    timer = setTimeout(close, ms);
  }

  function pause() {
    if (paused || timer === undefined) return;
    paused = true;
    clearTimeout(timer);
    timer = undefined;
    remaining = Math.max(0, remaining - (Date.now() - startedAt));
    props.onPause?.();
  }

  function resume() {
    if (!paused) return;
    paused = false;
    props.onResume?.();
    if (remaining > 0) startTimer(remaining);
  }

  createEffect(() => {
    if (visible() && duration > 0) {
      paused = false;
      startTimer(duration);
    } else if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  });

  onCleanup(() => {
    if (timer !== undefined) clearTimeout(timer);
  });

  function dismissClick(e: MouseEvent) {
    if (e.defaultPrevented || !(e.target as Element).closest('[data-toast-close]')) return;
    close();
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      props.onEscapeKeyDown?.(e);
      if (!e.defaultPrevented) close();
    }
  }

  function onPointerDown(e: PointerEvent) {
    if (e.button !== 0 || !e.isPrimary || (e.target as Element).closest('button,a,input')) return;
    el?.setPointerCapture(e.pointerId);
    swipeStart = { id: e.pointerId, x: e.clientX, y: e.clientY };
    setSwipeState('start');
    props.onSwipeStart?.(e);
  }

  function onPointerMove(e: PointerEvent) {
    if (swipeStart?.id !== e.pointerId || !el) return;
    const dx = e.clientX - swipeStart.x;
    const dy = e.clientY - swipeStart.y;
    const moveX = swipeDir === 'right' ? Math.max(0, dx) : swipeDir === 'left' ? Math.min(0, dx) : 0;
    const moveY = swipeDir === 'down' ? Math.max(0, dy) : swipeDir === 'up' ? Math.min(0, dy) : 0;
    el.style.setProperty('--krate-toast-swipe-move-x', moveX + 'px');
    el.style.setProperty('--krate-toast-swipe-move-y', moveY + 'px');
    setSwipeState('move');
    props.onSwipeMove?.(e);
  }

  function onPointerUp(e: PointerEvent) {
    if (swipeStart?.id !== e.pointerId || !el) return;
    const dx = e.clientX - swipeStart.x;
    const dy = e.clientY - swipeStart.y;
    swipeStart = null;
    const delta =
      swipeDir === 'right' ? dx : swipeDir === 'left' ? -dx : swipeDir === 'down' ? dy : -dy;
    if (e.type === 'pointerup' && delta >= threshold) {
      setSwipeState('end');
      props.onSwipeEnd?.(e);
      close();
    } else {
      el.style.setProperty('--krate-toast-swipe-move-x', '0px');
      el.style.setProperty('--krate-toast-swipe-move-y', '0px');
      setSwipeState('cancel');
      props.onSwipeCancel?.(e);
    }
  }

  const mergedRef = composeRefs(props.ref, (node: Element | null) => {
    el = node as HTMLElement | null;
  });

  const fullClass = "krate-toast" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "");
  const attrs = {
    ref: mergedRef,
    class: fullClass,
    'data-variant': props.variant || 'default',
    role: props.type === 'foreground' ? 'alert' : 'status',
    hidden: !visible() && !props.forceMount ? true : undefined,
    'data-state': visible() ? 'open' : 'closed',
    'data-swipe': swipeState(),
    'data-swipe-direction': swipeDir,
    onClick: dismissClick,
    onKeyDown,
    onPointerEnter: pause,
    onPointerLeave: resume,
    onFocusIn: pause,
    onFocusOut: resume,
    onPointerDown,
    onPointerMove,
    onPointerUp,
    onPointerCancel: onPointerUp,
    onLostPointerCapture: onPointerUp,
  };

  if (props.asChild) return <Slot {...attrs}>{props.children}</Slot>;
  return (
    <div {...attrs}>
      <div class="krate-toast-body">{props.children}</div>
      {props.closeButton !== false ? <ToastClose /> : null}
    </div>
  );
}
