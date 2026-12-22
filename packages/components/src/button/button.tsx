import './button.css';
import { Slot } from '@krate/runtime';
import type { NativeButtonProps } from '../native';

/** Every attribute and event of `<button>` is accepted and put on the element. */
export interface ButtonProps extends NativeButtonProps {
  children?: any;
  variant?: 'primary' | 'secondary' | 'outline' | 'ghost' | 'destructive' | 'link';
  size?: 'sm' | 'md' | 'lg' | 'icon';
  type?: 'button' | 'submit' | 'reset';
  /**
   * Shows a spinner over the label and ignores clicks and submits while true.
   * The button keeps its size, its focus and its accessible name. Passing it
   * hydrates this button.
   */
  loading?: boolean;
  /** Render the only child (a link, for example) with the button's classes and attributes. */
  asChild?: boolean;
}

export function Button(props: ButtonProps) {
  const { variant, size, type, loading, asChild, onClick, class: cls, className, children, ...rest } = props;
  const classes = "krate-button krate-button-" + (variant || "primary") + " krate-button-" + (size || "md") + (cls ? " " + cls : "") + (className ? " " + className : "");

  // aria-disabled instead of disabled: a disabled button would drop the focus.
  // Cancelling the click also cancels the submit it, or Enter in a field, makes.
  function clickUnlessLoading(e: any) {
    if (props.loading) {
      e.preventDefault();
      e.stopPropagation();
    } else if (onClick) {
      onClick(e);
    }
  }

  if (asChild) {
    return (
      <Slot aria-busy={loading ? "true" : undefined} aria-disabled={loading ? "true" : undefined} {...rest} onClick={loading === undefined ? onClick : clickUnlessLoading} class={classes}>
        {children}
      </Slot>
    );
  }

  return (
    <button
      aria-busy={loading ? "true" : undefined}
      aria-disabled={loading ? "true" : undefined}
      {...rest}
      onClick={loading === undefined ? onClick : clickUnlessLoading}
      class={classes}
      type={type || "button"}
    >
      {children}
    </button>
  );
}
