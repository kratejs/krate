import '../visually-hidden/visually-hidden.css';
import { Slot } from '@krate/runtime';
import type { NativeInputProps } from '../native';
import type { PartProps } from '../foundation/core';

/**
 * Every attribute and event of `<input>` is accepted and put on the switch
 * itself; `class` and `children` belong to the label around it.
 */
export interface SwitchProps extends NativeInputProps {
  /** Accessible label for the switch. */
  label?: string;
  thumb?: any;
  children?: any;
  onCheckedChange?: (checked: boolean) => void;
}

/**
 * Switch. Zero JS: a native checkbox with role=switch inside a label, styled
 * with `:checked`. It submits with a form under `name`/`value`, is named by the
 * label text and operable with Space.
 */
export function Switch(props: SwitchProps) {
  const { onCheckedChange, onChange, checked, disabled, thumb, label, class: cls, className, children, ...rest } = props;
  const stateAttr = checked !== undefined ? (checked ? 'checked' : 'unchecked') : undefined;
  return (
    <label
      class={"krate-switch" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      data-state={stateAttr}
      data-disabled={disabled ? '' : undefined}
    >
      <input
        checked={checked}
        disabled={disabled}
        data-state={stateAttr}
        data-disabled={disabled ? '' : undefined}
        onChange={
          onCheckedChange || checked !== undefined
            ? (event: any) => {
                if (onChange) onChange(event);
                if (!event.defaultPrevented && onCheckedChange) onCheckedChange(event.target.checked);
                if (checked !== undefined) event.target.checked = checked;
              }
            : onChange
        }
        {...rest}
        class="krate-switch-input"
        type="checkbox"
        role="switch"
      />
      {thumb || <SwitchThumb data-state={stateAttr} data-disabled={disabled ? '' : undefined} />}
      <span class="krate-visually-hidden">{label}</span>
      {children}
    </label>
  );
}

export interface SwitchThumbProps extends PartProps {
  children?: any;
  class?: string;
}

export function SwitchThumb(props: SwitchThumbProps = {}) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = cls || className || "krate-switch-thumb";
  if (asChild) return <Slot {...rest} class={fullClass} aria-hidden="true">{children}</Slot>;
  return <span {...rest} class={fullClass} aria-hidden="true">{children}</span>;
}

export interface Switch {
  Root: typeof Switch;
  Thumb: typeof SwitchThumb;
}

Switch.Root = Switch;
Switch.Thumb = SwitchThumb;
