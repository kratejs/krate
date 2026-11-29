// Reorder.Group and Reorder.Item for Krate pages: a list whose items are
// reordered by dragging. The elements are compiled like motion elements
// (this module writes what the compiler writes for <motion.ul>).

import { createContext, untrack } from '@krate/runtime';
import { __kmRef, isMotionValue, motionValue, transformMotionValue } from '@krate/motion/engine';
import { createReorderGroup, type ReorderContext } from '@krate/motion/engine';
import { dragFeatures } from '@krate/motion/engine/drag';
import { layoutFeatures } from '@krate/motion/engine/layout';
import { gestureFeatures } from '@krate/motion/engine/gestures';
import { MotionScope } from './context.js';
import type { MotionProps } from './types.js';

const ReorderCtx = createContext<ReorderContext<any> | null>(null);

type Attrs = {
  as?: string;
  class?: string;
  className?: string;
  id?: string;
  role?: string;
  title?: string;
  tabIndex?: number;
  'aria-label'?: string;
  'data-testid'?: string;
  ref?: unknown;
  children?: any;
};

export interface ReorderGroupProps<T> extends Omit<MotionProps, 'values'>, Attrs {
  axis?: 'x' | 'y';
  values: T[];
  onReorder: (values: T[]) => void;
}

export interface ReorderItemProps<T> extends Omit<MotionProps, 'values'>, Attrs {
  value: T;
}

function motionPropsOf(props: Record<string, any>): Record<string, any> {
  const out: Record<string, any> = {};
  for (const key of ['initial', 'animate', 'exit', 'transition', 'variants', 'custom', 'style', 'whileHover', 'whileTap', 'whileDrag', 'whileFocus', 'whileInView', 'onAnimationStart', 'onAnimationComplete', 'onDragStart', 'onDragEnd', 'onLayoutAnimationStart', 'onLayoutAnimationComplete', 'dragTransition', 'dragElastic', 'dragMomentum', 'dragListener', 'dragControls', 'dragConstraints']) {
    if (props[key] !== undefined) out[key] = props[key];
  }
  return out;
}

/** A list (`as`, default "ul") whose items are reordered by dragging them along `axis`. */
export function Group<T>(props: ReorderGroupProps<T>) {
  const scope = MotionScope.useContext();
  const ctx = createReorderGroup(() => props as any);
  const Tag = (props.as ?? 'ul') as 'ul';
  return (
    <Tag
      class={props.class ?? props.className}
      id={props.id}
      role={props.role}
      title={props.title}
      tabIndex={props.tabIndex}
      aria-label={props['aria-label']}
      data-testid={props['data-testid']}
      ref={__kmRef(() => motionPropsOf(props as any), props.ref, scope, props.as ?? 'ul', [gestureFeatures])}
    >
      <ReorderCtx.Provider value={ctx}>{props.children}</ReorderCtx.Provider>
    </Tag>
  );
}

/** An item of a Reorder.Group (`as`, default "li"), dragged along the group's axis. */
export function Item<T>(props: ReorderItemProps<T>) {
  const scope = MotionScope.useContext();
  const group = ReorderCtx.useContext();
  const Tag = (props.as ?? 'li') as 'li';
  const style: any = props.style;
  const x = style && isMotionValue(style.x) ? style.x : motionValue(0);
  const y = style && isMotionValue(style.y) ? style.y : motionValue(0);
  const zIndex = transformMotionValue([x, y], ([lx, ly]: number[]) => (lx || ly ? 1 : 'unset'));
  const getProps = (): Record<string, any> => {
    const g = group && (typeof group === 'function' ? (group as any)() : group);
    const axis = g ? g.axis : 'y';
    return {
      ...motionPropsOf(props as any),
      drag: axis,
      dragSnapToOrigin: true,
      layout: true,
      style: { ...(typeof style === 'object' ? style : {}), x, y, zIndex },
      onDrag: (event: PointerEvent, info: any) => {
        const { velocity } = info;
        if (velocity[axis] && g) g.updateOrder(props.value, axis === 'x' ? x.get() : y.get(), velocity[axis]);
        (props as any).onDrag?.(event, info);
      },
      onLayoutMeasure: (box: any) => {
        if (g) g.registerItem(props.value, box);
      },
    };
  };
  return (
    <Tag
      class={props.class ?? props.className}
      id={props.id}
      role={props.role}
      title={props.title}
      tabIndex={props.tabIndex}
      aria-label={props['aria-label']}
      data-testid={props['data-testid']}
      ref={__kmRef(getProps, props.ref, scope, props.as ?? 'li', [layoutFeatures, dragFeatures, gestureFeatures])}
      style={untrack(() => (typeof style === 'string' ? style : undefined))}
    >
      {props.children}
    </Tag>
  );
}
