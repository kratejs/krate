import { createContext, Slot } from '@krate/runtime';
import { useId } from 'react';
import type { NativeDivProps, NativeInputProps } from '../native';
import type { Direction, Orientation, PartProps } from '../foundation/core';

interface RadioGroupState {
  name?: string;
  value?: string;
  disabled?: boolean;
  required?: boolean;
  orientation?: Orientation;
}

const RadioGroupCtx = createContext<RadioGroupState>({});
const RadioItemCtx = createContext<{ checked: boolean; disabled?: boolean } | null>(null);

/**
 * Other attributes and events go on the group element. `onChange` on the group
 * runs when another item is chosen; `target.value` is the item's `value`.
 */
export interface RadioGroupProps extends NativeDivProps {
  asChild?: boolean;
  /** Value of the item chosen at first. The browser owns the choice afterwards. */
  defaultValue?: string;
  value?: string;
  onValueChange?: (value: string) => void;
  /** Submits the chosen value under this name in a form. */
  name?: string;
  /** Disables every item. */
  disabled?: boolean;
  required?: boolean;
  orientation?: Orientation;
  dir?: Direction;
  loop?: boolean;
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
  const {
    asChild,
    defaultValue,
    value,
    onValueChange,
    onChange,
    name,
    disabled,
    required,
    orientation,
    dir,
    loop,
    label,
    class: cls,
    className,
    children,
    ...rest
  } = props;
  // Radios exclude each other by name, so a group without one needs its own.
  const generatedName = useId();
  const fullClass = "krate-radio-group" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    'aria-label': label,
    'aria-required': required ? ("true" as const) : undefined,
    'aria-orientation': orientation,
    'data-orientation': orientation,
    'data-disabled': disabled ? '' : undefined,
    'data-loop': loop === false ? 'false' : undefined,
    dir,
    ...rest,
    class: fullClass,
    role: "radiogroup",
    onChange:
      onValueChange || value !== undefined
        ? (event: any) => {
            if (onChange) onChange(event);
            const input = event.target as HTMLInputElement;
            if (!event.defaultPrevented && onValueChange) onValueChange(input.value);
            if (value !== undefined) {
              for (const item of (event.currentTarget as HTMLElement).querySelectorAll('input[type=radio]')) {
                (item as HTMLInputElement).checked = (item as HTMLInputElement).value === value;
              }
            }
          }
        : onChange,
  };
  return (
    <RadioGroupCtx.Provider value={{ name: name || generatedName, value: value === undefined ? defaultValue : value, disabled, required, orientation }}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </RadioGroupCtx.Provider>
  );
}

/**
 * Every attribute and event of `<input>` is accepted and put on the radio
 * itself; `class` and `children` belong to the label around it.
 */
export interface RadioGroupItemProps extends NativeInputProps {
  value?: string;
  indicator?: any;
  children?: any;
}

export function RadioGroupItem(props: RadioGroupItemProps) {
  const { value, disabled, indicator, class: cls, className, children, ...rest } = props;
  const group = RadioGroupCtx.use();
  const isDisabled = Boolean(disabled || group.disabled);
  const isChecked = group.value !== undefined && group.value === value;
  const stateAttr = group.value !== undefined ? (isChecked ? 'checked' : 'unchecked') : undefined;
  return (
    <RadioItemCtx.Provider value={{ checked: isChecked, disabled: isDisabled }}>
      <label
        class={"krate-radio-item" + (cls ? " " + cls : "") + (className ? " " + className : "")}
        data-state={stateAttr}
        data-disabled={isDisabled ? '' : undefined}
      >
        <input
          name={group.name}
          required={group.required}
          defaultChecked={isChecked}
          data-state={stateAttr}
          data-disabled={isDisabled ? '' : undefined}
          {...rest}
          class="krate-radio-input"
          type="radio"
          value={value}
          disabled={isDisabled}
        />
        {indicator || <span class="krate-radio-indicator" aria-hidden="true" data-state={stateAttr} />}
        <span class="krate-radio-label">{children}</span>
      </label>
    </RadioItemCtx.Provider>
  );
}

export interface RadioGroupIndicatorProps extends PartProps {
  forceMount?: boolean;
}

export function RadioGroupIndicator(props: RadioGroupIndicatorProps = {}) {
  const item = RadioItemCtx.use();
  const { asChild, forceMount, class: cls, className, children, ...rest } = props;
  if (item && !item.checked && !forceMount) return null;
  const fullClass = "krate-radio-indicator" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    class: fullClass,
    'aria-hidden': 'true' as const,
    'data-state': item ? (item.checked ? 'checked' : 'unchecked') : undefined,
    'data-disabled': item?.disabled ? '' : undefined,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <span {...attrs}>{children}</span>;
}

export interface RadioGroup {
  Root: typeof RadioGroup;
  Item: typeof RadioGroupItem;
  Indicator: typeof RadioGroupIndicator;
}

RadioGroup.Root = RadioGroup;
RadioGroup.Item = RadioGroupItem;
RadioGroup.Indicator = RadioGroupIndicator;
