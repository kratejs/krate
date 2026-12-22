import './textarea.css';
import type { NativeTextareaProps } from '../native';

/**
 * Every attribute and event of `<textarea>` is accepted and put on the
 * element, in the React (`maxLength`) or HTML (`maxlength`) spelling.
 */
export interface TextareaProps extends NativeTextareaProps {}

export function Textarea(props: TextareaProps) {
  const { rows, class: cls, className, ...rest } = props;
  return (
    <textarea
      {...rest}
      class={"krate-textarea" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      rows={rows || 3}
    />
  );
}
