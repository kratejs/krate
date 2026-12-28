import { createContext, Slot } from '@krate/runtime';
import type { NativeButtonProps, NativeInputProps } from '../native';
import { createControllableState, type PartProps } from '../foundation/core';

interface PasswordToggleContextValue {
  visible: () => boolean;
  toggle: () => void;
}

const PasswordToggleCtx = createContext<PasswordToggleContextValue | null>(null);

/** Every attribute and event of `<input>` is accepted for the shorthand. */
export interface PasswordToggleFieldProps extends NativeInputProps {
  /** Render the show/hide button in shorthand mode (default true). */
  showToggle?: boolean;
  /** Controlled visibility state. */
  visible?: boolean;
  /** Initial visibility when uncontrolled. */
  defaultVisible?: boolean;
  /** Radix-spelled callback for visibility changes. */
  onVisiblityChange?: (visible: boolean) => void;
  /** Standard-spelled alias for visibility changes. */
  onVisibilityChange?: (visible: boolean) => void;
  asChild?: boolean;
  children?: any;
}

export function PasswordToggleField(props: PasswordToggleFieldProps) {
  const {
    showToggle,
    visible: controlled,
    defaultVisible = false,
    onVisiblityChange,
    onVisibilityChange,
    asChild,
    class: cls,
    className,
    ...rest
  } = props;
  const [visible, setVisible] = createControllableState(
    () => controlled,
    defaultVisible,
    (next) => {
      onVisiblityChange?.(next);
      onVisibilityChange?.(next);
    },
  );

  function toggle() {
    setVisible(!visible());
  }

  const fullClass = "krate-password-toggle-field" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const ctx: PasswordToggleContextValue = { visible, toggle };

  if ('children' in props) {
    const attrs = { class: fullClass, 'data-state': visible() ? 'visible' : 'hidden' };
    return (
      <PasswordToggleCtx.Provider value={ctx}>
        {asChild ? <Slot {...attrs}>{props.children}</Slot> : <div {...attrs}>{props.children}</div>}
      </PasswordToggleCtx.Provider>
    );
  }

  return (
    <div class={fullClass} data-state={visible() ? 'visible' : 'hidden'}>
      <input {...rest} class="krate-password-toggle-input" type={visible() ? "text" : "password"} />
      {showToggle === false ? null : (
        <button
          class="krate-password-toggle-button"
          type="button"
          onClick={toggle}
          aria-label={visible() ? "Hide password" : "Show password"}
          aria-pressed={visible() ? "true" : "false"}
          data-state={visible() ? "visible" : "hidden"}
        >
          {visible() ? "Hide" : "Show"}
        </button>
      )}
    </div>
  );
}

export interface PasswordToggleFieldInputProps extends NativeInputProps {
  asChild?: boolean;
}

export function PasswordToggleFieldInput(props: PasswordToggleFieldInputProps) {
  const ctx = PasswordToggleCtx.use();
  const { asChild, class: cls, className, ...rest } = props;
  const fullClass = "krate-password-toggle-input" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = { ...rest, class: fullClass, type: ctx?.visible() ? "text" : "password" };
  if (asChild) return <Slot {...attrs} />;
  return <input {...attrs} />;
}

export interface PasswordToggleFieldToggleProps extends NativeButtonProps {
  asChild?: boolean;
  children?: any;
}

export function PasswordToggleFieldToggle(props: PasswordToggleFieldToggleProps) {
  const ctx = PasswordToggleCtx.use();
  const { asChild, class: cls, className, onClick, children, ...rest } = props;
  const isVisible = () => Boolean(ctx?.visible());
  const fullClass = "krate-password-toggle-button" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    type: "button" as const,
    'aria-label': typeof children === 'string' ? undefined : isVisible() ? "Hide password" : "Show password",
    'aria-pressed': (isVisible() ? "true" : "false") as 'true' | 'false',
    'data-state': isVisible() ? "visible" : "hidden",
    ...rest,
    class: fullClass,
    onClick: (e: MouseEvent) => {
      (onClick as any)?.(e);
      if (!e.defaultPrevented) ctx?.toggle();
    },
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <button {...attrs}>{children ?? (isVisible() ? "Hide" : "Show")}</button>;
}

export interface PasswordToggleFieldIconProps extends PartProps {
  visible?: any;
  hidden?: any;
}

export function PasswordToggleFieldIcon(props: PasswordToggleFieldIconProps) {
  const ctx = PasswordToggleCtx.use();
  const { visible, hidden, asChild, class: cls, className, ...rest } = props;
  const content = ctx?.visible() ? visible : hidden;
  const fullClass = "krate-password-toggle-icon" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} aria-hidden="true" class={fullClass}>{content}</Slot>;
  return <span {...rest} aria-hidden="true" class={fullClass}>{content}</span>;
}

export function PasswordToggleFieldSlot(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-password-toggle-slot" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <span {...rest} class={fullClass}>{children}</span>;
}

export interface PasswordToggleField {
  Root: typeof PasswordToggleField;
  Input: typeof PasswordToggleFieldInput;
  Toggle: typeof PasswordToggleFieldToggle;
  Icon: typeof PasswordToggleFieldIcon;
  Slot: typeof PasswordToggleFieldSlot;
}

PasswordToggleField.Root = PasswordToggleField;
PasswordToggleField.Input = PasswordToggleFieldInput;
PasswordToggleField.Toggle = PasswordToggleFieldToggle;
PasswordToggleField.Icon = PasswordToggleFieldIcon;
PasswordToggleField.Slot = PasswordToggleFieldSlot;
