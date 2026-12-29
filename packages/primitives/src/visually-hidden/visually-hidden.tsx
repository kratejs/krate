import { Slot } from '@krate/runtime';
import './visually-hidden.css';

export interface VisuallyHiddenProps {
  asChild?: boolean;
  children?: any;
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
}

export function VisuallyHidden(props: VisuallyHiddenProps) {
  var children = props.children || "";
  if (props.asChild) return (
    <Slot class={"krate-visually-hidden" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} id={props.id}>
      {children}
    </Slot>
  );
  return (
    <span class={"krate-visually-hidden" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} id={props.id}>
      {children}
    </span>
  );
}
VisuallyHidden.Root = VisuallyHidden;
