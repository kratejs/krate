import './checkbox.css';
import type { NativeInputProps } from '../native';

/**
 * Every attribute and event of `<input>` is accepted and put on the checkbox
 * itself; `class` and `children` belong to the label around it.
 */
export interface CheckboxProps extends NativeInputProps {
  children?: any;
  /** Accessible name when there is no visible label text. */
  label?: string;
}

/**
 * Checkbox. Zero JS: a native `<input type="checkbox">` inside a label, styled
 * with `:checked`. It submits with a form under `name`/`value`, is operable with
 * Space, and works with `<Label htmlFor>` through `id`.
 */
export function Checkbox(props: CheckboxProps) {
  const { label, class: cls, className, children, ...rest } = props;
  return (
    <label class={"krate-checkbox" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
      <input aria-label={label} {...rest} class="krate-checkbox-input" type="checkbox" />
      <span class="krate-checkbox-box" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
          <path d="m5 12 5 5L20 7" />
        </svg>
      </span>
      <span class="krate-checkbox-label">{children}</span>
    </label>
  );
}
