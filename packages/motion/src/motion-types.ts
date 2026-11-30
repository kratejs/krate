// The component types of `motion.<tag>` in Krate pages.

import type { MotionProps, MotionStyle } from './types.js';

type Intrinsic = JSX.IntrinsicElements;

/** The props of `motion.<Tag>`: the element's attributes plus Motion props. */
export type HTMLMotionProps<Tag extends keyof Intrinsic> = Omit<Intrinsic[Tag], 'style' | keyof MotionProps> &
  MotionProps & {
    style?: MotionStyle | string;
    ref?: unknown;
    key?: string | number;
    children?: any;
  };

export type SVGMotionProps<Tag extends keyof Intrinsic> = HTMLMotionProps<Tag>;

export type MotionComponent<P> = (props: P & MotionProps & { ref?: unknown; key?: string | number }) => any;

export type MotionNamespace = { [Tag in keyof Intrinsic]: (props: HTMLMotionProps<Tag>) => any } & {
  /** A motion version of a component that passes `ref` and `style` to its element. */
  create<P>(component: ((props: P) => any) | string, options?: { forwardMotionProps?: boolean }): MotionComponent<P>;
  /** @deprecated use motion.create */
  <P>(component: ((props: P) => any) | string): MotionComponent<P>;
};
