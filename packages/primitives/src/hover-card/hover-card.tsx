import { useHoverDismiss } from '../overlay/hover';
import type { NativeDivProps } from '../native';
import './hover-card.css';
import { useId } from 'react';
import { createContext, createEffect, onCleanup, Slot } from '@krate/runtime';
import { composeRefs, createControllableState } from '../foundation/core';
import { OverlayArrow } from '../overlay/parts';
import { positionOverlay, type PositionOptions } from '../overlay/position';
import { Portal } from '../portal/portal';

interface HoverCardContextValue {
  id: string;
  open: () => boolean;
  setOpen: (next: boolean) => void;
  controlled: boolean;
  triggerRef: { current: HTMLElement | null };
  scheduleOpen: () => void;
  scheduleClose: () => void;
  cancelTimers: () => void;
}

const HoverCardCtx = createContext<HoverCardContextValue | null>(null);

export interface HoverCardProps {
  children?: any;
  /** Optional id for the content. Defaults to a per-instance id shared by the trigger and content. */
  id?: string;
  /** Controlled open state. */
  open?: boolean;
  /** Initial open state when uncontrolled. */
  defaultOpen?: boolean;
  /** Called when open state changes. */
  onOpenChange?: (open: boolean) => void;
  /** Delay in ms before opening on hover. */
  openDelay?: number;
  /** Delay in ms before closing after pointer leaves. */
  closeDelay?: number;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/**
 * Hover card. Shows on hover and keyboard focus. Supports controlled state,
 * configurable open/close delays, Portal, Arrow, and collision positioning.
 */
export function HoverCard(props: HoverCardProps) {
  const generated = useId();
  const given = props.id || "krate-hover-card-" + generated;
  const hasStateControl =
    props.open !== undefined ||
    props.defaultOpen !== undefined ||
    props.onOpenChange !== undefined ||
    props.openDelay !== undefined ||
    props.closeDelay !== undefined;

  const [isOpen, setIsOpen] = createControllableState(
    () => props.open,
    props.defaultOpen ?? false,
    props.onOpenChange,
  );
  const triggerRef = { current: null as HTMLElement | null };
  let openTimer: ReturnType<typeof setTimeout> | undefined;
  let closeTimer: ReturnType<typeof setTimeout> | undefined;

  function cancelTimers() {
    if (openTimer !== undefined) {
      clearTimeout(openTimer);
      openTimer = undefined;
    }
    if (closeTimer !== undefined) {
      clearTimeout(closeTimer);
      closeTimer = undefined;
    }
  }

  function scheduleOpen() {
    cancelTimers();
    const delay = props.openDelay ?? 0;
    if (delay > 0) openTimer = setTimeout(() => setIsOpen(true), delay);
    else setIsOpen(true);
  }

  function scheduleClose() {
    cancelTimers();
    const delay = props.closeDelay ?? 0;
    if (delay > 0) closeTimer = setTimeout(() => setIsOpen(false), delay);
    else setIsOpen(false);
  }

  onCleanup(cancelTimers);

  const hover = useHoverDismiss();

  function onEnter(event: Event) {
    hover.onEnter(event);
    if (hasStateControl) scheduleOpen();
  }

  function onLeave(event: Event) {
    hover.onLeave(event);
    if (hasStateControl) scheduleClose();
  }

  function onKeyDown(event: KeyboardEvent) {
    hover.onKeyDown(event);
    if (event.key === 'Escape' && hasStateControl) {
      cancelTimers();
      setIsOpen(false);
    }
  }

  function onFocusIn() {
    if (hasStateControl) {
      cancelTimers();
      setIsOpen(true);
    }
  }

  function onBlur(event: FocusEvent) {
    hover.onBlur(event);
    if (hasStateControl) {
      const root = event.currentTarget as HTMLElement;
      if (!root.contains(event.relatedTarget as Node | null)) scheduleClose();
    }
  }

  const ctx: HoverCardContextValue = {
    id: given,
    open: isOpen,
    setOpen: setIsOpen,
    controlled: hasStateControl,
    triggerRef,
    scheduleOpen,
    scheduleClose,
    cancelTimers,
  };

  return (
    <HoverCardCtx.Provider value={ctx}>
      <span
        class={"krate-hover-card" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")}
        data-state={hasStateControl ? (isOpen() ? 'open' : 'closed') : undefined}
        onMouseEnter={onEnter}
        onMouseLeave={onLeave}
        onFocus={onFocusIn}
        onKeyDown={onKeyDown}
        onBlur={onBlur}
      >
        {props.children}
      </span>
    </HoverCardCtx.Provider>
  );
}

export interface HoverCardTriggerProps extends NativeDivProps {
  children?: any;
  /** Attach the card to the single child element (a link or button) instead of a focusable span. */
  asChild?: boolean;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function HoverCardTrigger(props: HoverCardTriggerProps) {
  const ctx = HoverCardCtx.use();
  const { asChild, children, class: cls, className: alias, ref, ...rest } = props;
  let className = "krate-hover-card-trigger";
  if (cls) className += " " + cls;
  if (alias) className += " " + alias;
  const mergedRef = composeRefs(ref, (el: Element | null) => {
    if (ctx) ctx.triggerRef.current = el as HTMLElement | null;
  });
  const stateAttr = ctx?.controlled ? (ctx.open() ? 'open' : 'closed') : undefined;
  if (asChild) {
    return (
      <Slot {...rest} ref={mergedRef} class={className} data-state={stateAttr} aria-describedby={ctx?.id || undefined}>
        {children}
      </Slot>
    );
  }
  return (
    <span {...rest} ref={mergedRef} class={className} tabIndex={0} data-state={stateAttr} aria-describedby={ctx?.id || undefined}>
      {children}
    </span>
  );
}

export interface HoverCardPortalProps {
  children?: any;
  container?: Element | DocumentFragment;
  forceMount?: boolean;
}

export function HoverCardPortal(props: HoverCardPortalProps) {
  return <Portal container={props.container}>{props.children}</Portal>;
}

export interface HoverCardArrowProps extends NativeDivProps {
  asChild?: boolean;
  width?: number;
  height?: number;
  class?: string;
  className?: string;
}

export function HoverCardArrow(props: HoverCardArrowProps) {
  const { class: cls, className, width, height, style, ...rest } = props;
  const dims: Record<string, string> = {};
  if (width) dims.width = width + 'px';
  if (height) dims.height = height + 'px';
  return (
    <OverlayArrow
      {...rest}
      style={width || height ? { ...dims, ...(typeof style === 'object' ? style : {}) } : style}
      class={"krate-hover-card-arrow" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}

export interface HoverCardContentProps extends NativeDivProps, PositionOptions {
  asChild?: boolean;
  forceMount?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function HoverCardContent(props: HoverCardContentProps) {
  const ctx = HoverCardCtx.use();
  const {
    asChild,
    forceMount,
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
    if (!hasPos || !contentEl || !ctx?.triggerRef.current) return;
    contentEl.dataset.floating = 'hover-card';
    const stop = positionOverlay(ctx.triggerRef.current, contentEl, undefined, {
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
    });
    onCleanup(stop);
  });



  const mergedRef = composeRefs(ref, (node: Element | null) => {
    contentEl = node as HTMLElement | null;
  });
  const stateAttr = ctx?.controlled ? (ctx.open() ? 'open' : 'closed') : undefined;
  const fullClass = "krate-hover-card-content" + (cls ? " " + cls : "") + (alias ? " " + alias : "");
  const onMouseEnter = () => ctx?.controlled && ctx.cancelTimers();
  const onMouseLeave = () => ctx?.controlled && ctx.scheduleClose();

  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={mergedRef}
        hidden={ctx?.controlled && !ctx.open() && !forceMount}
        class={fullClass}
        role="group"
        id={ctx?.id || undefined}
        data-state={stateAttr}
        onMouseEnter={onMouseEnter}
        onMouseLeave={onMouseLeave}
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
      role="group"
      id={ctx?.id || undefined}
      data-state={stateAttr}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
      {children}
    </span>
  );
}

export interface HoverCard {
  Root: typeof HoverCard;
  Trigger: typeof HoverCardTrigger;
  Portal: typeof HoverCardPortal;
  Content: typeof HoverCardContent;
  Arrow: typeof HoverCardArrow;
}

HoverCard.Root = HoverCard;
HoverCard.Trigger = HoverCardTrigger;
HoverCard.Portal = HoverCardPortal;
HoverCard.Content = HoverCardContent;
HoverCard.Arrow = HoverCardArrow;
