import './switch.css';
import '../visually-hidden/visually-hidden.css';
import type { NativeInputProps } from '../native';

/**
 * Every attribute and event of `<input>` is accepted and put on the switch
 * itself; `class` and `children` belong to the label around it.
 */
export interface SwitchProps extends NativeInputProps {
  /** Accessible label for the switch. */
  label?: string;
  children?: any;
}

/**
 * Switch. Zero JS: a native checkbox with role=switch inside a label, styled
 * with `:checked`. It submits with a form under `name`/`value`, is named by the
 * label text and operable with Space.
 */
export function Switch(props: SwitchProps) {
  const { label, class: cls, className, children, ...rest } = props;
  return (
    <label class={"krate-switch" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
      <input {...rest} class="krate-switch-input" type="checkbox" role="switch" />
      <span class="krate-switch-thumb" />
      <span class="krate-visually-hidden">{label}</span>
      {children}
    </label>
  );
}
