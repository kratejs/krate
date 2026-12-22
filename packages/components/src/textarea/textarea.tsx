import './textarea.css';
import type { NativeTextareaProps } from '../native';
import { TextareaField } from './textarea-field';

/**
 * Every attribute and event of `<textarea>` is accepted and put on the
 * element, in the React (`maxLength`) or HTML (`maxlength`) spelling.
 */
export interface TextareaProps extends NativeTextareaProps {
  /**
   * Grows with its text from `rows` up to `maxRows`. CSS does it where
   * `field-sizing` is supported, a small script elsewhere.
   */
  autoGrow?: boolean;
  /** Rows to grow to before the text scrolls. No limit when omitted. */
  maxRows?: number;
  /** Shows the number of characters, out of `maxLength` when it is set. */
  showCount?: boolean;
  /** What screen readers hear about the room left, after a pause in typing. */
  countText?: (left: number, max: number) => string;
}

export function Textarea(props: TextareaProps) {
  // Its own component, so a plain textarea stays free of page JavaScript.
  if (props.autoGrow || props.showCount) return <TextareaField {...props} />;
  const { rows, autoGrow: _grow, maxRows: _max, showCount: _count, countText: _text, class: cls, className, ...rest } = props;
  return (
    <textarea
      {...rest}
      class={"krate-textarea" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      rows={rows || 3}
    />
  );
}
