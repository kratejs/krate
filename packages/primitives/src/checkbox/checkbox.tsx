import './checkbox.css';
import { createContext, Slot } from '@krate/runtime';
import type { NativeInputProps } from '../native';
import { composeRefs, type PartProps } from '../foundation/core';

export type CheckedState = boolean | 'indeterminate';

const CheckboxCtx = createContext<{ state: CheckedState; disabled?: boolean } | null>(null);

/**
 * Every attribute and event of `<input>` is accepted and put on the checkbox
 * itself; `class` and `children` belong to the label around it.
 */
export interface CheckboxProps extends Omit<NativeInputProps, 'checked' | 'defaultChecked'> {
  checked?: CheckedState;
  defaultChecked?: CheckedState;
  indicator?: any;
  children?: any;
  onCheckedChange?: (checked: CheckedState) => void;
  /** Accessible name when there is no visible label text. */
  label?: string;
}

/**
 * Checkbox. Zero JS for uncontrolled boolean checkboxes: a native `<input type="checkbox">`
 * inside a label, styled with `:checked`. Supports `checked="indeterminate"`,
 * `Checkbox.Indicator` with `forceMount`, and `data-state` / `data-disabled`.
 */
export function Checkbox(props: CheckboxProps) {
  if (props.checked === 'indeterminate' || (props.checked === undefined && props.defaultChecked === 'indeterminate')) {
    return <IndeterminateCheckbox {...props} />;
  }
  const { onCheckedChange, onChange, checked, defaultChecked, indicator, label, disabled, class: cls, className, children, ...rest } = props;
  const boolChecked = checked === undefined ? undefined : checked === true;
  const boolDefault = defaultChecked === undefined ? undefined : defaultChecked === true;
  const stateAttr = checked !== undefined ? (checked ? 'checked' : 'unchecked') : undefined;
  return (
    <label
      class={"krate-checkbox" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      data-state={stateAttr}
      data-disabled={disabled ? '' : undefined}
    >
      <input
        checked={boolChecked}
        defaultChecked={boolDefault}
        disabled={disabled}
        data-state={stateAttr}
        data-disabled={disabled ? '' : undefined}
        onChange={
          onCheckedChange || checked !== undefined
            ? (event: any) => {
                if (onChange) onChange(event);
                if (!event.defaultPrevented && onCheckedChange) onCheckedChange(event.target.checked);
                if (checked !== undefined) event.target.checked = checked === true;
              }
            : onChange
        }
        aria-label={label}
        {...rest}
        class="krate-checkbox-input"
        type="checkbox"
      />
      {indicator || <span class="krate-checkbox-box" aria-hidden="true" data-state={stateAttr} />}
      <span class="krate-checkbox-label">{children}</span>
    </label>
  );
}

function IndeterminateCheckbox(props: CheckboxProps) {
  const { onCheckedChange, onChange, checked, defaultChecked, indicator, label, disabled, class: cls, className, children, ref, ...rest } = props;
  const inputRef = composeRefs(ref, (el: Element | null) => {
    if (el) (el as HTMLInputElement).indeterminate = true;
  });
  return (
    <CheckboxCtx.Provider value={{ state: 'indeterminate', disabled: Boolean(disabled) }}>
      <label
        class={"krate-checkbox" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        data-state="indeterminate"
        data-disabled={disabled ? '' : undefined}
      >
        <input
          ref={inputRef}
          checked={false}
          defaultChecked={defaultChecked === true ? true : undefined}
          disabled={disabled}
          aria-checked="mixed"
          data-state="indeterminate"
          data-disabled={disabled ? '' : undefined}
          onChange={(event: any) => {
            onChange?.(event);
            const input = event.target as HTMLInputElement;
            if (!event.defaultPrevented) onCheckedChange?.(input.checked);
            if (checked !== undefined || event.defaultPrevented) {
              input.checked = false;
              input.indeterminate = true;
              return;
            }
            input.removeAttribute('aria-checked');
            const state = input.checked ? 'checked' : 'unchecked';
            input.dataset.state = state;
            const label = input.closest('label');
            if (label) {
              label.dataset.state = state;
              const indicator = label.querySelector<HTMLElement>('.krate-checkbox-box');
              if (indicator) indicator.dataset.state = state;
            }
          }}
          aria-label={label}
          {...rest}
          class="krate-checkbox-input"
          type="checkbox"
        />
        {indicator || <CheckboxIndicator />}
        <span class="krate-checkbox-label">{children}</span>
      </label>
    </CheckboxCtx.Provider>
  );
}

export interface CheckboxIndicatorProps extends PartProps {
  forceMount?: boolean;
  children?: any;
  class?: string;
}

export function CheckboxIndicator(props: CheckboxIndicatorProps = {}) {
  const ctx = CheckboxCtx.use();
  const { asChild, forceMount, class: cls, className, children, ...rest } = props;
  if (ctx && ctx.state === false && !forceMount) return null;
  const stateAttr = ctx ? (ctx.state === 'indeterminate' ? 'indeterminate' : ctx.state ? 'checked' : 'unchecked') : undefined;
  const fullClass = cls || className || "krate-checkbox-box";
  const attrs = {
    ...rest,
    class: fullClass,
    'aria-hidden': 'true' as const,
    'data-state': stateAttr,
    'data-disabled': ctx?.disabled ? '' : undefined,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export interface Checkbox {
  Root: typeof Checkbox;
  Indicator: typeof CheckboxIndicator;
}

Checkbox.Root = Checkbox;
Checkbox.Indicator = CheckboxIndicator;
