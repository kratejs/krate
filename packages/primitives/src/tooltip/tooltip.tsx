import { useHoverDismiss } from '../overlay/hover';
import type { NativeDivProps } from '../native';
import './tooltip.css';
import { useId } from 'react';
import { createContext, createEffect, onCleanup, Slot } from '@krate/runtime';
import { composeRefs, createControllableState } from '../foundation/core';
import { OverlayArrow } from '../overlay/parts';
import { positionOverlay, type PositionOptions } from '../overlay/position';
import { Portal } from '../portal/portal';

interface TooltipProviderContextValue {
  delayDuration: number;
  skipDelayDuration: number;
  disableHoverableContent: boolean;
  isOpenDelayed: () => boolean;
  onOpen: () => void;
  onClose: () => void;
}

const TooltipProviderCtx = createContext<TooltipProviderContextValue | null>(null);

export interface TooltipProviderProps {
  children?: any;
  /** The duration from when the pointer enters the trigger until the tooltip opens. Defaults to 700ms. */
  delayDuration?: number;
  /** How much time a user has to enter another trigger without incurring a delay again. Defaults to 300ms. */
  skipDelayDuration?: number;
  /** Prevents tooltip content from remaining open when hovering over it. */
  disableHoverableContent?: boolean;
}

export function TooltipProvider(props: TooltipProviderProps) {
  const delayDuration = props.delayDuration ?? 700;
  const skipDelayDuration = props.skipDelayDuration ?? 300;
  const disableHoverableContent = props.disableHoverableContent ?? false;
  let delayed = true;
  let skipTimer: ReturnType<typeof setTimeout> | undefined;

  onCleanup(() => {
    if (skipTimer !== undefined) clearTimeout(skipTimer);
  });

  const value: TooltipProviderContextValue = {
    delayDuration,
    skipDelayDuration,
    disableHoverableContent,
    isOpenDelayed: () => delayed,
    onOpen: () => {
      if (skipTimer !== undefined) {
        clearTimeout(skipTimer);
        skipTimer = undefined;
      }
      delayed = false;
    },
    onClose: () => {
      if (skipTimer !== undefined) clearTimeout(skipTimer);
      if (skipDelayDuration > 0) {
        skipTimer = setTimeout(() => {
          delayed = true;
        }, skipDelayDuration);
      } else {
        delayed = true;
      }
    },
  };

  return <TooltipProviderCtx.Provider value={value}>{props.children}</TooltipProviderCtx.Provider>;
}

interface TooltipContextValue {
  id: string;
  open: () => boolean;
  setOpen: (next: boolean) => void;
  controlled: boolean;
  stateAttr: () => 'closed' | 'delayed-open' | 'instant-open';
  disableHoverableContent: boolean;
  triggerRef: { current: HTMLElement | null };
  cancelTimer: () => void;
  closeNow: () => void;
}

const TooltipCtx = createContext<TooltipContextValue | null>(null);

export interface TooltipProps {
  children?: any;
  /** Optional id for the content. Defaults to a per-instance id shared by the trigger and content. */
  id?: string;
  /** Controlled open state. */
  open?: boolean;
  /** Initial open state when uncontrolled. */
  defaultOpen?: boolean;
  /** Called when open state changes. */
  onOpenChange?: (open: boolean) => void;
  /** Override provider delayDuration in ms. */
  delayDuration?: number;
  /** Override provider disableHoverableContent. */
  disableHoverableContent?: boolean;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Tooltip. Shows on hover and keyboard focus. Supports Tooltip.Provider with
 * delayDuration / skipDelayDuration, controlled state, Portal, Arrow, and positioning.
 */
export function Tooltip(props: TooltipProps) {
  const generated = useId();
  const given = props.id || "krate-tooltip-" + generated;
  const provider = TooltipProviderCtx.use();
  const hasStateControl =
    props.open !== undefined ||
    props.defaultOpen !== undefined ||
    props.onOpenChange !== undefined ||
    props.delayDuration !== undefined ||
    provider !== null;

  const delayDuration = props.delayDuration ?? provider?.delayDuration ?? 0;
  const disableHoverableContent = props.disableHoverableContent ?? provider?.disableHoverableContent ?? false;

  const [isOpen, setIsOpen] = createControllableState(
    () => props.open,
    props.defaultOpen ?? false,
    (next) => {
      if (next) provider?.onOpen();
      else provider?.onClose();
      props.onOpenChange?.(next);
    },
  );
  const triggerRef = { current: null as HTMLElement | null };
  let wasDelayed = false;
  let openTimer: ReturnType<typeof setTimeout> | undefined;

  function cancelTimer() {
    if (openTimer !== undefined) {
      clearTimeout(openTimer);
      openTimer = undefined;
    }
  }

  function closeNow() {
    cancelTimer();
    setIsOpen(false);
  }

  onCleanup(cancelTimer);

  const hover = useHoverDismiss();

  function onEnter(event: Event) {
    hover.onEnter(event);
    if (!hasStateControl) return;
    cancelTimer();
    const shouldDelay = delayDuration > 0 && (provider ? provider.isOpenDelayed() : true);
    if (shouldDelay) {
      wasDelayed = true;
      openTimer = setTimeout(() => setIsOpen(true), delayDuration);
    } else {
      wasDelayed = false;
      setIsOpen(true);
    }
  }

  function onLeave(event: Event) {
    hover.onLeave(event);
    if (hasStateControl) closeNow();
  }

  function onFocusIn() {
    if (!hasStateControl) return;
    cancelTimer();
    wasDelayed = false;
    setIsOpen(true);
  }

  function onKeyDown(event: KeyboardEvent) {
    hover.onKeyDown(event);
    if (event.key === 'Escape' && hasStateControl) closeNow();
  }

  function onBlur(event: FocusEvent) {
    hover.onBlur(event);
    if (hasStateControl) {
      const root = event.currentTarget as HTMLElement;
      if (!root.contains(event.relatedTarget as Node | null)) closeNow();
    }
  }

  const stateAttr = (): 'closed' | 'delayed-open' | 'instant-open' => {
    if (!isOpen()) return 'closed';
    return wasDelayed ? 'delayed-open' : 'instant-open';
  };

  const ctx: TooltipContextValue = {
    id: given,
    open: isOpen,
    setOpen: setIsOpen,
    controlled: hasStateControl,
    stateAttr,
    disableHoverableContent,
    triggerRef,
    cancelTimer,
    closeNow,
  };

  return (
    <TooltipCtx.Provider value={ctx}>
      <span
        class={"krate-tooltip" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")}
        data-state={hasStateControl ? stateAttr() : undefined}
        onMouseEnter={onEnter}
        onMouseLeave={onLeave}
        onFocus={onFocusIn}
        onKeyDown={onKeyDown}
        onBlur={onBlur}
      >
        {props.children}
      </span>
    </TooltipCtx.Provider>
  );
}

export interface TooltipTriggerProps extends NativeDivProps {
  children?: any;
  /** Describe the single child element (a button or link) instead of wrapping it in a focusable span. */
  asChild?: boolean;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function TooltipTrigger(props: TooltipTriggerProps) {
  const ctx = TooltipCtx.use();
  const { asChild, children, class: cls, className: alias, ref, ...rest } = props;
  let className = "krate-tooltip-trigger";
  if (cls) className += " " + cls;
  if (alias) className += " " + alias;
  const mergedRef = composeRefs(ref, (el: Element | null) => {
    if (ctx) ctx.triggerRef.current = el as HTMLElement | null;
  });
  const state = ctx?.controlled ? ctx.stateAttr() : undefined;
  if (asChild) {
    return (
      <Slot {...rest} ref={mergedRef} class={className} data-state={state} aria-describedby={ctx?.id || undefined}>
        {children}
      </Slot>
    );
  }
  return (
    <span {...rest} ref={mergedRef} class={className} tabIndex={0} data-state={state} aria-describedby={ctx?.id || undefined}>
      {children}
    </span>
  );
}

export interface TooltipPortalProps {
  children?: any;
  container?: Element | DocumentFragment;
  forceMount?: boolean;
}

export function TooltipPortal(props: TooltipPortalProps) {
  return <Portal container={props.container}>{props.children}</Portal>;
}

export interface TooltipArrowProps extends NativeDivProps {
  asChild?: boolean;
  width?: number;
  height?: number;
  class?: string;
  className?: string;
}

export function TooltipArrow(props: TooltipArrowProps) {
  const { class: cls, className, width, height, style, ...rest } = props;
  const dims: Record<string, string> = {};
  if (width) dims.width = width + 'px';
  if (height) dims.height = height + 'px';
  return (
    <OverlayArrow
      {...rest}
      style={width || height ? { ...dims, ...(typeof style === 'object' ? style : {}) } : style}
      class={"krate-tooltip-arrow" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}

export interface TooltipContentProps extends NativeDivProps, PositionOptions {
  asChild?: boolean;
  forceMount?: boolean;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  onPointerDownOutside?: (event: PointerEvent) => void;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function TooltipContent(props: TooltipContentProps) {
  const ctx = TooltipCtx.use();
  const {
    asChild,
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    children,
    class: cls,
    className: alias,
    side,
    align,
    sideOffset,
    alignOffset,
    arrowPadding,
    avoidCollisions,
    collisionBoundary,
    collisionPadding,
    sticky,
    hideWhenDetached,
    updatePositionStrategy,
    onPlaced,
    ref,
    ...rest
  } = props;
  let contentEl: HTMLElement | null = null;
  const hasPos = Boolean(
    side ||
      align ||
      sideOffset !== undefined ||
      alignOffset !== undefined ||
      arrowPadding !== undefined ||
      avoidCollisions !== undefined ||
      collisionBoundary ||
      collisionPadding !== undefined ||
      sticky ||
      hideWhenDetached ||
      updatePositionStrategy ||
      onPlaced,
  );

  createEffect(() => {
    if (ctx?.controlled && !ctx.open()) return;
    if (!contentEl) return;
    const cleanups: Array<() => void> = [];
    if (hasPos && ctx?.triggerRef.current) {
      contentEl.dataset.floating = 'tooltip';
      cleanups.push(
        positionOverlay(ctx.triggerRef.current, contentEl, undefined, {
          side,
          align,
          sideOffset,
          alignOffset,
          arrowPadding,
          avoidCollisions,
          collisionBoundary,
          collisionPadding,
          sticky,
          hideWhenDetached,
          updatePositionStrategy,
          onPlaced,
        }),
      );
    }
    if (onEscapeKeyDown || onPointerDownOutside) {
      const doc = contentEl.ownerDocument;
      const onKey = (e: KeyboardEvent) => {
        if (e.key === 'Escape') {
          onEscapeKeyDown?.(e);
          if (!e.defaultPrevented) ctx?.closeNow();
        }
      };
      const onDown = (e: PointerEvent) => {
        if (contentEl && !contentEl.contains(e.target as Node) && !ctx?.triggerRef.current?.contains(e.target as Node)) {
          onPointerDownOutside?.(e);
          if (!e.defaultPrevented) ctx?.closeNow();
        }
      };
      doc.addEventListener('keydown', onKey);
      doc.addEventListener('pointerdown', onDown);
      cleanups.push(() => {
        doc.removeEventListener('keydown', onKey);
        doc.removeEventListener('pointerdown', onDown);
      });
    }
    onCleanup(() => cleanups.forEach((fn) => fn()));
  });



  const mergedRef = composeRefs(ref, (node: Element | null) => {
    contentEl = node as HTMLElement | null;
  });
  const state = ctx?.controlled ? ctx.stateAttr() : undefined;
  const fullClass = "krate-tooltip-content" + (cls ? " " + cls : "") + (alias ? " " + alias : "");
  const onMouseEnter = () => {
    if (ctx?.controlled && ctx.disableHoverableContent) ctx.closeNow();
  };

  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={mergedRef}
        hidden={ctx?.controlled && !ctx.open() && !forceMount}
        class={fullClass}
        role="tooltip"
        id={ctx?.id || undefined}
        data-state={state}
        onMouseEnter={onMouseEnter}
      >
        {children}
      </Slot>
    );
  }
  return (
    <span
      {...rest}
      ref={mergedRef}
      hidden={ctx?.controlled && !ctx.open() && !forceMount}
      class={fullClass}
      role="tooltip"
      id={ctx?.id || undefined}
      data-state={state}
      onMouseEnter={onMouseEnter}
    >
      {children}
    </span>
  );
}

export interface Tooltip {
  Provider: typeof TooltipProvider;
  Root: typeof Tooltip;
  Trigger: typeof TooltipTrigger;
  Portal: typeof TooltipPortal;
  Content: typeof TooltipContent;
  Arrow: typeof TooltipArrow;
}

Tooltip.Provider = TooltipProvider;
Tooltip.Root = Tooltip;
Tooltip.Trigger = TooltipTrigger;
Tooltip.Portal = TooltipPortal;
Tooltip.Content = TooltipContent;
Tooltip.Arrow = TooltipArrow;
