import './button.css';
import { Slot } from '@krate/runtime';
import type { NativeButtonProps } from '../native';

/** Every attribute and event of `<button>` is accepted and put on the element. */
export interface ButtonProps extends NativeButtonProps {
  children?: any;
  variant?: 'primary' | 'secondary' | 'outline' | 'ghost' | 'destructive' | 'link';
  size?: 'sm' | 'md' | 'lg' | 'icon';
  type?: 'button' | 'submit' | 'reset';
  /** Render the only child (a link, for example) with the button's classes and attributes. */
  asChild?: boolean;
}

export function Button(props: ButtonProps) {
  const { variant, size, type, asChild, class: cls, className, children, ...rest } = props;
  const classes = "krate-button krate-button-" + (variant || "primary") + " krate-button-" + (size || "md") + (cls ? " " + cls : "") + (className ? " " + className : "");

  if (asChild) {
    return <Slot {...rest} class={classes}>{children}</Slot>;
  }

  return (
    <button
      {...rest}
      class={classes}
      type={type || "button"}
    >
      {children}
    </button>
  );
}
