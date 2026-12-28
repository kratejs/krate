import { Slot } from '@krate/runtime';
import './aspect-ratio.css';

export interface AspectRatioProps {
  asChild?: boolean;
  children?: any;
  ratio?: number;
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
}

export function AspectRatio(props: AspectRatioProps) {
  var children = props.children || "";
  var ratio = props.ratio || 1;
  var paddingBottom = (1 / ratio) * 100;

  if (props.asChild) return <Slot id={props.id} class={props.class || props.className} style={"aspect-ratio:" + ratio}>{children}</Slot>;
  return (
    <div class={"krate-aspect-ratio" + (props.class ? " " + props.class : "") + (props.className ? " " + props.className : "")} id={props.id} style={"padding-bottom: " + paddingBottom + "%; position: relative;"}>
      <div class="krate-aspect-ratio-content">
        {children}
      </div>
    </div>
  );
}

AspectRatio.Root = AspectRatio;
