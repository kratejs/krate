import type { NativeDivProps } from '../native';
import { Slot, createScope, createCSSGroup } from '@krate/runtime';
import { OverlayBridge } from '../overlay/overlay-bridge';
import { composeRefs } from '../foundation/core';
import { OverlayBackdrop, OverlayPortal, overlayRef, type OverlayOptions } from '../overlay/parts';

const DialogCtx = createScope<string | null>();

export interface DialogProps extends NativeDivProps {
  asChild?: boolean;
  label?: string;
  /** Whether interaction outside the dialog is blocked. Defaults to true. */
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

/** Modal dialog. CSS state via a context-provided CSS scope (`as: 'dialog'`). */
export function Dialog(props: DialogProps) {
  const open = createCSSGroup<string>(null, { as: 'dialog', label: props.label });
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
  const modalAttr = modal === false ? 'false' : undefined;
  return (
    <DialogCtx.Provider value={open}>
      {controlledOpen !== undefined || onOpenChange ? <OverlayBridge open={controlledOpen} onOpenChange={onOpenChange} /> : null}
      {asChild ? (
        <Slot {...rest} data-modal={modalAttr} class={"krate-dialog" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          {children}
        </Slot>
      ) : (
        <div {...rest} data-modal={modalAttr} class={"krate-dialog" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          {children}
        </div>
      )}
    </DialogCtx.Provider>
  );
}

export interface DialogTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DialogTrigger(props: DialogTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = DialogCtx.use();
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-dialog-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
        {children}
      </Slot>
    );
  }
  return (
    <button {...rest} type="button" class={"krate-dialog-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
      {children}
    </button>
  );
}

export interface DialogPortalProps {
  children?: any;
  container?: HTMLElement;
  forceMount?: boolean;
}

export function DialogPortal(props: DialogPortalProps) {
  return <OverlayPortal {...props} />;
}

export interface DialogOverlayProps extends NativeDivProps {
  asChild?: boolean;
  forceMount?: boolean;
  children?: any;
  class?: string;
  className?: string;
}

export function DialogOverlay(props: DialogOverlayProps) {
  const { class: cls, className, ...rest } = props;
  return (
    <OverlayBackdrop
      {...rest}
      class={"krate-dialog-overlay" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}

export interface DialogContentProps extends NativeDivProps, OverlayOptions {
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

function hasDialogCallbacks(opts: OverlayOptions) {
  return Boolean(
    opts.onEscapeKeyDown ||
      opts.onPointerDownOutside ||
      opts.onInteractOutside ||
      opts.onOpenAutoFocus ||
      opts.onCloseAutoFocus,
  );
}

export function DialogContent(props: DialogContentProps) {
  const {
    asChild,
    children,
    class: cls,
    className,
    value,
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    onInteractOutside,
    onOpenAutoFocus,
    onCloseAutoFocus,
    ref,
    ...rest
  } = props;
  const open = DialogCtx.use();
  const opts: OverlayOptions = {
    forceMount,
    onEscapeKeyDown,
    onPointerDownOutside,
    onInteractOutside,
    onOpenAutoFocus,
    onCloseAutoFocus,
  };
  const attachedRef = hasDialogCallbacks(opts) ? composeRefs(ref, overlayRef(opts, 'dialog')) : ref;
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={attachedRef}
        data-force-mount={forceAttr}
        class={"krate-dialog-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        role="dialog"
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
      class={"krate-dialog-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      role="dialog"
      {...open.panel(value)}
    >
      {children}
    </div>
  );
}

export interface DialogTitleProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DialogTitle(props: DialogTitleProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-dialog-title" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="title">
        {children}
      </Slot>
    );
  }
  return (
    <h2 {...rest} class={"krate-dialog-title" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="title">
      {children}
    </h2>
  );
}

export interface DialogDescriptionProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DialogDescription(props: DialogDescriptionProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-dialog-description" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="desc">
        {children}
      </Slot>
    );
  }
  return (
    <p {...rest} class={"krate-dialog-description" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="desc">
      {children}
    </p>
  );
}

export interface DialogCloseProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function DialogClose(props: DialogCloseProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const open = DialogCtx.use();
  if (asChild) {
    return (
      <Slot
        {...rest}
        class={"krate-dialog-close" + (cls ? " " + cls : "") + (className ? " " + className : "")}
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
      class={"krate-dialog-close" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      {...open.close()}
      aria-label={children ? undefined : "Close"}
    >
      {children}
    </button>
  );
}

export interface Dialog {
  Root: typeof Dialog;
  Trigger: typeof DialogTrigger;
  Portal: typeof DialogPortal;
  Overlay: typeof DialogOverlay;
  Content: typeof DialogContent;
  Title: typeof DialogTitle;
  Description: typeof DialogDescription;
  Close: typeof DialogClose;
}

Dialog.Root = Dialog;
Dialog.Trigger = DialogTrigger;
Dialog.Portal = DialogPortal;
Dialog.Overlay = DialogOverlay;
Dialog.Content = DialogContent;
Dialog.Title = DialogTitle;
Dialog.Description = DialogDescription;
Dialog.Close = DialogClose;
