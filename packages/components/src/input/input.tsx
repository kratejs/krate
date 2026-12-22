import './input.css';
import type { NativeInputProps } from '../native';

/**
 * Every attribute and event of `<input>` is accepted and put on the element,
 * in the React (`maxLength`) or HTML (`maxlength`) spelling.
 */
export interface InputProps extends NativeInputProps {
  /** Input type (default "text"). */
  type?: string;
}

export function Input(props: InputProps) {
  const { type, class: cls, className, ...rest } = props;
  return (
    <input
      {...rest}
      class={"krate-input" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      type={type || "text"}
    />
  );
}
