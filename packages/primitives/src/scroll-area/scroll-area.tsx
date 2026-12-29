import { Slot } from '@krate/runtime';
import './scroll-area.css';
import type { Direction } from '../foundation/core';
import {
  CompoundScrollArea,
  ScrollAreaViewport,
  ScrollAreaScrollbar,
  ScrollAreaThumb,
  ScrollAreaCorner,
  type ScrollAreaScrollbarProps,
} from './scroll-area-parts';

export { ScrollAreaViewport, ScrollAreaScrollbar, ScrollAreaThumb, ScrollAreaCorner };
export type { ScrollAreaScrollbarProps };

export interface ScrollAreaProps {
  asChild?: boolean;
  orientation?: 'vertical' | 'horizontal' | 'both';
  /** Scrollbar visibility mode. */
  type?: 'auto' | 'always' | 'scroll' | 'hover';
  /** Delay in ms before hiding scrollbars when type is "scroll" or "hover". */
  scrollHideDelay?: number;
  dir?: Direction;
  maxHeight?: string;
  children?: any;
  /** Accessible name; the area is a focusable region so keyboard users can scroll it. */
  label?: string;
  /** Extra classes for the root element. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  id?: string;
}

/**
 * Scroll container. Uses the native scrollbar with zero JavaScript by default.
 * Compose with `ScrollArea.Viewport`, `ScrollArea.Scrollbar`, `ScrollArea.Thumb`,
 * and `ScrollArea.Corner` for custom-styled scrollbars and drag handling.
 */
export function ScrollArea(props: ScrollAreaProps) {
  const orientation = props.orientation || 'vertical';
  if (!props.type && !props.scrollHideDelay && !props.dir) {
    if (props.asChild) {
      return (
        <Slot
          class={'krate-scroll-area krate-scroll-area-' + orientation + (props.class ? ' ' + props.class : '') + (props.className ? ' ' + props.className : '')}
          id={props.id}
          role="region"
          aria-label={props.label || 'Scrollable content'}
          style={props.maxHeight ? 'max-height:' + props.maxHeight : undefined}
          tabIndex={0}
        >
          {props.children}
        </Slot>
      );
    }
    return (
      <div
        class={'krate-scroll-area krate-scroll-area-' + orientation + (props.class ? ' ' + props.class : '') + (props.className ? ' ' + props.className : '')}
        id={props.id}
        role="region"
        aria-label={props.label || 'Scrollable content'}
        style={props.maxHeight ? 'max-height:' + props.maxHeight : undefined}
        tabIndex={0}
      >
        {props.children}
      </div>
    );
  }
  return <CompoundScrollArea {...props} />;
}

export interface ScrollArea {
  Root: typeof ScrollArea;
  Viewport: typeof ScrollAreaViewport;
  Scrollbar: typeof ScrollAreaScrollbar;
  Thumb: typeof ScrollAreaThumb;
  Corner: typeof ScrollAreaCorner;
}

ScrollArea.Root = ScrollArea;
ScrollArea.Viewport = ScrollAreaViewport;
ScrollArea.Scrollbar = ScrollAreaScrollbar;
ScrollArea.Thumb = ScrollAreaThumb;
ScrollArea.Corner = ScrollAreaCorner;
