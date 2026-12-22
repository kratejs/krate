import './label.css';
import type { NativeLabelProps } from '../native';

/** Every attribute and event of `<label>` is accepted and put on the element. */
export interface LabelProps extends NativeLabelProps {
  children?: any;
  disabled?: boolean;
  required?: boolean;
}

export function Label(props: LabelProps) {
  const { disabled, required, class: cls, className, children, ...rest } = props;
  return (
    <label
      {...rest}
      class={"krate-label" + (disabled ? " krate-label-disabled" : "") + (cls ? " " + cls : "") + (className ? " " + className : "")}
    >
      {children}
      {required ? <span class="krate-label-required">*</span> : null}
    </label>
  );
}
