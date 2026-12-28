import type { NativeDivProps } from '../native';
import { Slot, createScope, createCSSGroup } from '@krate/runtime';
import { OverlayBridge } from '../overlay/overlay-bridge';
import { composeRefs } from '../foundation/core';
import { OverlayAnchor, OverlayArrow, OverlayPortal, overlayRef, type OverlayOptions } from '../overlay/parts';

const PopoverCtx = createScope<string | null>();

export interface PopoverProps extends NativeDivProps {
  asChild?: boolean;
  label?: string;
  /** Whether interaction outside the popover is blocked. Defaults to false. */
  modal?: boolean;
  /** Value of the content shown initially (a literal, like Tabs `defaultValue`). */
  defaultValue?: string;
  /** Open the first content initially. */
  defaultOpen?: boolean;
  /** Controlled state: true opens the first content, false closes it. Hydrates a small bridge. */
  open?: boolean;
  /** Called with the new state when the overlay opens or closes. Hydrates a small bridge. */
  onOpenChange?: (open: boolean) => void;
  /** Element id: a handle for `openOverlay('#id')` / `closeOverlay('#id')`. */
  id?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

/** Popover. CSS state via a context-provided CSS scope. */
export function Popover(props: PopoverProps) {
  const open = createCSSGroup<string>(null, { as: 'popover', label: props.label });
  const {
    asChild,
    label: _label,
    modal,
    defaultValue: _defaultValue,
    defaultOpen: _defaultOpen,
    open: controlledOpen,
    onOpenChange,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  const modalAttr = modal ? 'true' : undefined;
  return (
    <PopoverCtx.Provider value={open}>
      {controlledOpen !== undefined || onOpenChange ? <OverlayBridge open={controlledOpen} onOpenChange={onOpenChange} /> : null}
      {asChild ? (
        <Slot {...rest} data-modal={modalAttr} class={"krate-popover" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          {children}
        </Slot>
      ) : (
        <div {...rest} data-modal={modalAttr} class={"krate-popover" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          {children}
        </div>
      )}
    </PopoverCtx.Provider>
  );
}

export interface PopoverTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function PopoverTrigger(props: PopoverTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = PopoverCtx.use();
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-popover-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
        {children}
      </Slot>
    );
  }
  return (
    <button {...rest} type="button" class={"krate-popover-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
      {children}
    </button>
  );
}

export interface PopoverAnchorProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  className?: string;
}

export function PopoverAnchor(props: PopoverAnchorProps) {
  const { class: cls, className, ...rest } = props;
  return <OverlayAnchor {...rest} class={"krate-popover-anchor" + (cls ? " " + cls : "") + (className ? " " + className : "")} />;
}

export interface PopoverPortalProps {
  children?: any;
  container?: HTMLElement;
  forceMount?: boolean;
}

export function PopoverPortal(props: PopoverPortalProps) {
  return <OverlayPortal {...props} />;
}

export interface PopoverArrowProps extends NativeDivProps {
  asChild?: boolean;
  width?: number;
  height?: number;
  class?: string;
  className?: string;
}

export function PopoverArrow(props: PopoverArrowProps) {
  const { class: cls, className, width, height, style, ...rest } = props;
  const dims: Record<string, string> = {};
  if (width) dims.width = width + 'px';
  if (height) dims.height = height + 'px';
  return (
    <OverlayArrow
      {...rest}
      style={width || height ? { ...dims, ...(typeof style === 'object' ? style : {}) } : style}
      class={"krate-popover-arrow" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}

export interface PopoverTitleProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  className?: string;
}

export function PopoverTitle(props: PopoverTitleProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-popover-title" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="title">
        {children}
      </Slot>
    );
  }
  return (
    <h2 {...rest} class={"krate-popover-title" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="title">
      {children}
    </h2>
  );
}

export interface PopoverDescriptionProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  className?: string;
}

export function PopoverDescription(props: PopoverDescriptionProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-popover-description" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="desc">
        {children}
      </Slot>
    );
  }
  return (
    <p {...rest} class={"krate-popover-description" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="desc">
      {children}
    </p>
  );
}

export interface PopoverContentProps extends NativeDivProps, OverlayOptions {
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

function hasPopoverOptions(opts: OverlayOptions) {
  return Boolean(
    opts.side ||
      opts.align ||
      opts.sideOffset !== undefined ||
      opts.alignOffset !== undefined ||
      opts.arrowPadding !== undefined ||
      opts.avoidCollisions !== undefined ||
      opts.collisionBoundary ||
      opts.collisionPadding !== undefined ||
      opts.sticky ||
      opts.hideWhenDetached ||
      opts.updatePositionStrategy ||
      opts.onPlaced ||
      opts.onEscapeKeyDown ||
      opts.onPointerDownOutside ||
      opts.onInteractOutside ||
      opts.onOpenAutoFocus ||
      opts.onCloseAutoFocus,
  );
}

export function PopoverContent(props: PopoverContentProps) {
  const {
    asChild,
    children,
    class: cls,
    className,
    value,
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
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    onInteractOutside,
    onOpenAutoFocus,
    onCloseAutoFocus,
    ref,
    ...rest
  } = props;
  const open = PopoverCtx.use();
  const opts: OverlayOptions = {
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
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    onInteractOutside,
    onOpenAutoFocus,
    onCloseAutoFocus,
  };
  const attachedRef = hasPopoverOptions(opts) ? composeRefs(ref, overlayRef(opts, 'popover')) : ref;
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={attachedRef}
        data-force-mount={forceAttr}
        class={"krate-popover-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        {...open.panel(value)}
      >
        {children}
      </Slot>
    );
  }
  return (
    <div
      {...rest}
      ref={attachedRef}
      data-force-mount={forceAttr}
      class={"krate-popover-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      {...open.panel(value)}
    >
      {children}
    </div>
  );
}

export interface PopoverCloseProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function PopoverClose(props: PopoverCloseProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const open = PopoverCtx.use();
  if (asChild) {
    return (
      <Slot
        {...rest}
        class={"krate-popover-close" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        {...open.close()}
        aria-label={children ? undefined : "Close"}
      >
        {children}
      </Slot>
    );
  }
  return (
    <button
      {...rest}
      type="button"
      class={"krate-popover-close" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      {...open.close()}
      aria-label={children ? undefined : "Close"}
    >
      {children}
    </button>
  );
}

export interface Popover {
  Root: typeof Popover;
  Trigger: typeof PopoverTrigger;
  Anchor: typeof PopoverAnchor;
  Portal: typeof PopoverPortal;
  Content: typeof PopoverContent;
  Arrow: typeof PopoverArrow;
  Title: typeof PopoverTitle;
  Description: typeof PopoverDescription;
  Close: typeof PopoverClose;
}

Popover.Root = Popover;
Popover.Trigger = PopoverTrigger;
Popover.Anchor = PopoverAnchor;
Popover.Portal = PopoverPortal;
Popover.Content = PopoverContent;
Popover.Arrow = PopoverArrow;
Popover.Title = PopoverTitle;
Popover.Description = PopoverDescription;
Popover.Close = PopoverClose;
