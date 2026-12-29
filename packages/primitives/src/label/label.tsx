import { Slot } from '@krate/runtime';
import type { NativeLabelProps } from '../native';

/** Every attribute and event of `<label>` is accepted and put on the element. */
export interface LabelProps extends NativeLabelProps {
  children?: any;
  asChild?: boolean;
  disabled?: boolean;
  required?: boolean;
}

export function Label(props: LabelProps) {
  const { asChild, disabled, required, class: cls, className, children, ...rest } = props;
  if (asChild) return <Slot {...rest} class={"krate-label" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</Slot>;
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

Label.Root = Label;
