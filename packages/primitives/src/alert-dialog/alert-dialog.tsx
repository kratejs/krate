import type { NativeDivProps } from '../native';
import { Slot, createScope, createCSSGroup } from '@krate/runtime';
import { OverlayBridge } from '../overlay/overlay-bridge';
import { composeRefs } from '../foundation/core';
import { OverlayBackdrop, OverlayPortal, overlayRef, type OverlayOptions } from '../overlay/parts';

const AlertDialogCtx = createScope<string | null>();

export interface AlertDialogProps extends NativeDivProps {
  asChild?: boolean;
  label?: string;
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

/** Confirmation dialog. CSS state via a context-provided CSS scope (`as: 'modal'`). */
export function AlertDialog(props: AlertDialogProps) {
  const open = createCSSGroup<string>(null, { as: 'modal', label: props.label });
  const {
    asChild,
    label: _label,
    defaultValue: _defaultValue,
    defaultOpen: _defaultOpen,
    open: controlledOpen,
    onOpenChange,
    children,
    class: cls,
    className,
    ...rest
  } = props;
  return (
    <AlertDialogCtx.Provider value={open}>
      {controlledOpen !== undefined || onOpenChange ? <OverlayBridge open={controlledOpen} onOpenChange={onOpenChange} /> : null}
      {asChild ? (
        <Slot {...rest} class={"krate-alert-dialog" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          {children}
        </Slot>
      ) : (
        <div {...rest} class={"krate-alert-dialog" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
          {children}
        </div>
      )}
    </AlertDialogCtx.Provider>
  );
}

export interface AlertDialogTriggerProps extends NativeDivProps {
  disabled?: boolean;
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AlertDialogTrigger(props: AlertDialogTriggerProps) {
  const { asChild, children, class: cls, className, value, ...rest } = props;
  const open = AlertDialogCtx.use();
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-alert-dialog-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
        {children}
      </Slot>
    );
  }
  return (
    <button {...rest} type="button" class={"krate-alert-dialog-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.trigger(value)}>
      {children}
    </button>
  );
}

export interface AlertDialogPortalProps {
  children?: any;
  container?: HTMLElement;
  forceMount?: boolean;
}

export function AlertDialogPortal(props: AlertDialogPortalProps) {
  return <OverlayPortal {...props} />;
}

export interface AlertDialogOverlayProps extends NativeDivProps {
  asChild?: boolean;
  forceMount?: boolean;
  children?: any;
  class?: string;
  className?: string;
}

export function AlertDialogOverlay(props: AlertDialogOverlayProps) {
  const { class: cls, className, ...rest } = props;
  return (
    <OverlayBackdrop
      {...rest}
      class={"krate-alert-dialog-overlay" + (cls ? " " + cls : "") + (className ? " " + className : "")}
    />
  );
}

export interface AlertDialogContentProps extends NativeDivProps, OverlayOptions {
  asChild?: boolean;
  value?: string;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

function hasAlertCallbacks(opts: OverlayOptions) {
  return Boolean(opts.onEscapeKeyDown || opts.onOpenAutoFocus || opts.onCloseAutoFocus);
}

export function AlertDialogContent(props: AlertDialogContentProps) {
  const {
    asChild,
    children,
    class: cls,
    className,
    value,
    forceMount,
    onEscapeKeyDown,
    onOpenAutoFocus,
    onCloseAutoFocus,
    ref,
    ...rest
  } = props;
  const open = AlertDialogCtx.use();
  const opts: OverlayOptions = { forceMount, onEscapeKeyDown, onOpenAutoFocus, onCloseAutoFocus };
  const attachedRef = hasAlertCallbacks(opts) ? composeRefs(ref, overlayRef(opts, 'alert-dialog')) : ref;
  const forceAttr = forceMount ? 'true' : undefined;
  if (asChild) {
    return (
      <Slot
        {...rest}
        ref={attachedRef}
        data-force-mount={forceAttr}
        class={"krate-alert-dialog-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        role="alertdialog"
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
      class={"krate-alert-dialog-content" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      role="alertdialog"
      {...open.panel(value)}
    >
      {children}
    </div>
  );
}

export interface AlertDialogTitleProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AlertDialogTitle(props: AlertDialogTitleProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-alert-dialog-title" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="title">
        {children}
      </Slot>
    );
  }
  return (
    <h2 {...rest} class={"krate-alert-dialog-title" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="title">
      {children}
    </h2>
  );
}

export interface AlertDialogDescriptionProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AlertDialogDescription(props: AlertDialogDescriptionProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-alert-dialog-description" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="desc">
        {children}
      </Slot>
    );
  }
  return (
    <p {...rest} class={"krate-alert-dialog-description" + (cls ? " " + cls : "") + (className ? " " + className : "")} data-ka="desc">
      {children}
    </p>
  );
}

export interface AlertDialogActionProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AlertDialogAction(props: AlertDialogActionProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const open = AlertDialogCtx.use();
  if (asChild) {
    return (
      <Slot {...rest} class={"krate-alert-dialog-action" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.close()}>
        {children}
      </Slot>
    );
  }
  return (
    <button {...rest} type="button" class={"krate-alert-dialog-action" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.close()}>
      {children}
    </button>
  );
}

export interface AlertDialogCancelProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  class?: string;
  /** Alias of `class`. */
  className?: string;
}

export function AlertDialogCancel(props: AlertDialogCancelProps) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const open = AlertDialogCtx.use();
  if (asChild) {
    return (
      <Slot {...rest} data-cancel="" class={"krate-alert-dialog-cancel" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.close()}>
        {children}
      </Slot>
    );
  }
  return (
    <button {...rest} type="button" data-cancel="" class={"krate-alert-dialog-cancel" + (cls ? " " + cls : "") + (className ? " " + className : "")} {...open.close()}>
      {children}
    </button>
  );
}

export interface AlertDialog {
  Root: typeof AlertDialog;
  Trigger: typeof AlertDialogTrigger;
  Portal: typeof AlertDialogPortal;
  Overlay: typeof AlertDialogOverlay;
  Content: typeof AlertDialogContent;
  Title: typeof AlertDialogTitle;
  Description: typeof AlertDialogDescription;
  Action: typeof AlertDialogAction;
  Cancel: typeof AlertDialogCancel;
}

AlertDialog.Root = AlertDialog;
AlertDialog.Trigger = AlertDialogTrigger;
AlertDialog.Portal = AlertDialogPortal;
AlertDialog.Overlay = AlertDialogOverlay;
AlertDialog.Content = AlertDialogContent;
AlertDialog.Title = AlertDialogTitle;
AlertDialog.Description = AlertDialogDescription;
AlertDialog.Action = AlertDialogAction;
AlertDialog.Cancel = AlertDialogCancel;
