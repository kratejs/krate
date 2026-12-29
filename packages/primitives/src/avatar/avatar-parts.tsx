import { createContext, createSignal, onCleanup, onMount, Slot } from '@krate/runtime';
import type { PartProps } from '../foundation/core';
import type { AvatarProps } from './avatar';

export type ImageLoadingStatus = 'idle' | 'loading' | 'loaded' | 'error';

interface AvatarContextValue {
  status: () => ImageLoadingStatus;
  setStatus: (status: ImageLoadingStatus) => void;
}

const AvatarCtx = createContext<AvatarContextValue | null>(null);

export function StatefulAvatar(props: AvatarProps) {
  const { asChild, src, alt, fallback, size, class: cls, className, id, children } = props;
  const [status, setStatus] = createSignal<ImageLoadingStatus>(src ? 'loading' : 'idle');
  const text = fallback || "?";
  const fullClass = "krate-avatar krate-avatar-" + (size || "md") + (cls ? " " + cls : "") + (className ? " " + className : "");
  const content = children || (src ? <AvatarImage src={src} alt={alt || ""} fallback={text} /> : <AvatarFallback>{text}</AvatarFallback>);
  return (
    <AvatarCtx.Provider value={{ status, setStatus }}>
      {asChild ? <Slot class={fullClass} id={id}>{content}</Slot> : <span class={fullClass} id={id}>{content}</span>}
    </AvatarCtx.Provider>
  );
}

export interface AvatarImageProps extends PartProps {
  src?: string;
  alt?: string;
  fallback?: string;
  onLoadingStatusChange?: (status: ImageLoadingStatus) => void;
}

/** The image, coordinating load/error status with `Avatar.Fallback`. */
export function AvatarImage(props: AvatarImageProps) {
  const ctx = AvatarCtx.use();
  const { asChild, src, alt, fallback, onLoadingStatusChange, class: cls, className, ...rest } = props;
  const [failed, setFailed] = createSignal(false);

  function update(next: ImageLoadingStatus) {
    ctx?.setStatus(next);
    onLoadingStatusChange?.(next);
  }

  onMount(() => {
    if (!src) {
      setFailed(true);
      update('error');
    } else {
      update('loading');
    }
  });

  if (failed()) {
    return fallback ? <span class="krate-avatar-fallback">{fallback}</span> : null;
  }

  const fullClass = "krate-avatar-image" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    src,
    alt: alt ?? '',
    onLoad: () => update('loaded'),
    onError: () => {
      setFailed(true);
      update('error');
    },
  };
  if (asChild) return <Slot {...attrs} />;
  return <img {...attrs} />;
}

export interface AvatarFallbackProps extends PartProps {
  /** Delay in ms before rendering the fallback to avoid flash on fast connections. */
  delayMs?: number;
  children?: any;
}

export function AvatarFallback(props: AvatarFallbackProps) {
  const ctx = AvatarCtx.use();
  const { asChild, delayMs, class: cls, className, children, ...rest } = props;
  const [canRender, setCanRender] = createSignal(delayMs === undefined || delayMs <= 0);

  onMount(() => {
    if (delayMs && delayMs > 0) {
      const timer = setTimeout(() => setCanRender(true), delayMs);
      onCleanup(() => clearTimeout(timer));
    }
  });

  if (!canRender()) return null;
  if (ctx && ctx.status() === 'loaded') return null;

  const fullClass = "krate-avatar-fallback" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <span {...rest} class={fullClass}>{children}</span>;
}
