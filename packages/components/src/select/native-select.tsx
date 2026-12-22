import './select.css';
import type { NativeSelectElementProps } from '../native';

export interface SelectOption {
  value: string;
  label?: string;
  disabled?: boolean;
}

/**
 * Every attribute and event of `<select>` is accepted and put on the element.
 * Options come from `options`, from `<option>` children, or both.
 */
export interface NativeSelectProps extends NativeSelectElementProps {
  /** Accessible name. */
  label?: string;
  /** Shown while nothing is chosen; it cannot be picked. */
  placeholder?: string;
  options?: SelectOption[];
  children?: any;
}

/**
 * Native `<select>`. Zero JS, full keyboard/SR support, submits with a form,
 * and works with data-driven options of any size.
 */
export function NativeSelect(props: NativeSelectProps) {
  const { label, placeholder, options, value, defaultValue, class: cls, className, children, ...rest } = props;
  return (
    <select
      aria-label={label}
      {...rest}
      class={"krate-native-select" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      value={value !== undefined ? value : defaultValue}
    >
      {placeholder ? (
        <option value="" disabled hidden selected={value === undefined && !defaultValue}>
          {placeholder}
        </option>
      ) : null}
      {(options || []).map(function (o) {
        return (
          <option value={o.value} disabled={o.disabled}>
            {o.label || o.value}
          </option>
        );
      })}
      {children}
    </select>
  );
}
