import './toast.css';
import { Head, Slot } from '@krate/runtime';
import type { NativeButtonProps, NativeDivProps } from '../native';
import type { PartProps } from '../foundation/core';
import {
  SignalToast,
  ToastProvider,
  ToastViewport,
  type SwipeDirection,
  type ToastProviderProps,
  type ToastViewportProps,
} from './toast-parts';

export { toast, type ToastOptions, type ToastHandle, type ToastPromiseMessages, type ToastConfig } from './toast-api';
export { ToastProvider, ToastViewport };
export type { SwipeDirection, ToastProviderProps, ToastViewportProps };

export interface ToastProps extends NativeDivProps {
  asChild?: boolean;
  variant?: 'default' | 'success' | 'destructive';
  /** Announcement urgency: foreground (assertive) or background (polite). */
  type?: 'foreground' | 'background';
  /** Auto-dismiss duration in ms. 0 disables auto-dismiss. */
  duration?: number;
  forceMount?: boolean;
  children?: any;
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  onPause?: () => void;
  onResume?: () => void;
  onSwipeStart?: (event: PointerEvent) => void;
  onSwipeMove?: (event: PointerEvent) => void;
  onSwipeEnd?: (event: PointerEvent) => void;
  onSwipeCancel?: (event: PointerEvent) => void;
  closeButton?: boolean;
}

export function Toast(props: ToastProps) {
  if (
    props.open === undefined &&
    !props.onOpenChange &&
    props.duration === undefined &&
    !props.onEscapeKeyDown &&
    !props.onPause &&
    !props.onResume &&
    !props.onSwipeStart &&
    !props.onSwipeMove &&
    !props.onSwipeEnd &&
    !props.onSwipeCancel &&
    !props.forceMount
  ) {
    return (
      <>
        <Head><script data-krate-once="krate-toast" data-krate-boot="" dangerouslySetInnerHTML={{ __html: toastScript }} /></Head>
        <div
          class={"krate-toast" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")}
          data-krate-toast=""
          data-variant={props.variant || 'default'}
          role={props.type === 'foreground' ? 'alert' : 'status'}
          hidden={props.defaultOpen === false}
          data-state={props.defaultOpen === false ? 'closed' : 'open'}
        >
          <div class="krate-toast-body">{props.children}</div>
          {props.closeButton !== false ? <ToastClose /> : null}
        </div>
      </>
    );
  }
  return <SignalToast {...props} />;
}

const toastScript = `if(!window.__krateToastClose){
window.__krateToastClose=1;
document.addEventListener("click",function(e){
var b=e.target.closest("[data-toast-close]"),t=b&&b.closest("[data-krate-toast]");
if(t&&!e.defaultPrevented){t.hidden=true;t.dataset.state="closed"}
});
}`;

export interface ToastActionProps extends NativeButtonProps {
  /** Alternative text for screen readers describing how to perform this action later. */
  altText: string;
  asChild?: boolean;
  children?: any;
}

export function ToastAction(props: ToastActionProps) {
  const { asChild, altText, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-toast-action" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) {
    return (
      <Slot {...rest} data-alt-text={altText} class={fullClass}>
        {children}
      </Slot>
    );
  }
  return (
    <button type="button" {...rest} data-alt-text={altText} class={fullClass}>
      {children}
    </button>
  );
}

export function ToastClose(props: NativeButtonProps & { asChild?: boolean; children?: any } = {}) {
  const { asChild, children, class: cls, className, ...rest } = props;
  const fullClass = "krate-toast-close" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot data-toast-close="true" class={fullClass} {...rest}>{children}</Slot>;
  return <button type="button" data-toast-close="true" class={fullClass} {...rest}>{children || "Close"}</button>;
}

export interface ToastTitleProps extends PartProps {
  children?: any;
}

export function ToastTitle(props: ToastTitleProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-toast-title" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <div {...rest} class={fullClass}>{children}</div>;
}

export interface ToastDescriptionProps extends PartProps {
  children?: any;
}

export function ToastDescription(props: ToastDescriptionProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-toast-description" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <div {...rest} class={fullClass}>{children}</div>;
}

export interface Toast {
  Provider: typeof ToastProvider;
  Viewport: typeof ToastViewport;
  Root: typeof Toast;
  Title: typeof ToastTitle;
  Description: typeof ToastDescription;
  Action: typeof ToastAction;
  Close: typeof ToastClose;
}

Toast.Provider = ToastProvider;
Toast.Viewport = ToastViewport;
Toast.Root = SignalToast;
Toast.Title = ToastTitle;
Toast.Description = ToastDescription;
Toast.Action = ToastAction;
Toast.Close = ToastClose;
