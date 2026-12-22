import './radio-group.css';
import { createContext } from '@krate/runtime';
import { useId } from 'react';
import type { NativeDivProps, NativeInputProps } from '../native';

interface RadioGroupState {
  name?: string;
  value?: string;
  disabled?: boolean;
  required?: boolean;
}

const RadioGroupCtx = createContext<RadioGroupState>({});

/**
 * Other attributes and events go on the group element. `onChange` on the group
 * runs when another item is chosen; `target.value` is the item's `value`.
 */
export interface RadioGroupProps extends NativeDivProps {
  /** Value of the item chosen at first. The browser owns the choice afterwards. */
  defaultValue?: string;
  /** Submits the chosen value under this name in a form. */
  name?: string;
  /** Disables every item. */
  disabled?: boolean;
  required?: boolean;
  /** Accessible name of the group. */
  label?: string;
  children?: any;
}

/**
 * Radio group. Zero JS: native `<input type="radio">` elements inside labels,
 * styled with `:checked`. The browser gives the arrow keys, form submission and
 * validation.
 */
export function RadioGroup(props: RadioGroupProps) {
  const { defaultValue, name, disabled, required, label, class: cls, className, children, ...rest } = props;
  // Radios exclude each other by name, so a group without one needs its own.
  const generatedName = useId();
  return (
    <RadioGroupCtx.Provider value={{ name: name || generatedName, value: defaultValue, disabled, required }}>
      <div
        aria-label={label}
        aria-required={required ? "true" : undefined}
        {...rest}
        class={"krate-radio-group" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        role="radiogroup"
      >
        {children}
      </div>
    </RadioGroupCtx.Provider>
  );
}

/**
 * Every attribute and event of `<input>` is accepted and put on the radio
 * itself; `class` and `children` belong to the label around it.
 */
export interface RadioGroupItemProps extends NativeInputProps {
  value?: string;
  children?: any;
}

/** @deprecated Use `RadioGroup.Item` instead. */
export function RadioGroupItem(props: RadioGroupItemProps) {
  const { value, disabled, class: cls, className, children, ...rest } = props;
  const group = RadioGroupCtx.use();
  return (
    <label class={"krate-radio-item" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
      <input
        name={group.name}
        required={group.required}
        defaultChecked={group.value !== undefined && group.value === value}
        {...rest}
        class="krate-radio-input"
        type="radio"
        value={value}
        disabled={disabled || group.disabled}
      />
      <span class="krate-radio-indicator" aria-hidden="true" />
      <span class="krate-radio-label">{children}</span>
    </label>
  );
}

export interface RadioGroup {
  Item: typeof RadioGroupItem;
}

RadioGroup.Item = RadioGroupItem;
