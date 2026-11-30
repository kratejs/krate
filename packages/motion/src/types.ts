// Types of Motion props shared by the Krate and the Preact builds, after
// motion/react's.

import type { AnimationPlaybackControls, MotionValue } from './engine/motion-value.js';
import type { Transition } from './engine/animation.js';
import type { DragControls, PanInfo, Point } from './engine/drag.js';
import type { EventInfo } from './engine/gestures.js';
import type { LegacyAnimationControls } from './engine/animate.js';

export type { Transition, MotionValue, AnimationPlaybackControls, PanInfo, Point, EventInfo, DragControls, LegacyAnimationControls };

type StyleValue = string | number | undefined | null;

/** Transform shorthands and other values Motion animates on HTML and SVG elements. */
export interface TransformProperties {
  x?: StyleValue;
  y?: StyleValue;
  z?: StyleValue;
  translateX?: StyleValue;
  translateY?: StyleValue;
  translateZ?: StyleValue;
  rotate?: StyleValue;
  rotateX?: StyleValue;
  rotateY?: StyleValue;
  rotateZ?: StyleValue;
  scale?: StyleValue;
  scaleX?: StyleValue;
  scaleY?: StyleValue;
  scaleZ?: StyleValue;
  skew?: StyleValue;
  skewX?: StyleValue;
  skewY?: StyleValue;
  originX?: StyleValue;
  originY?: StyleValue;
  originZ?: StyleValue;
  perspective?: StyleValue;
  transformPerspective?: StyleValue;
}

export interface SVGPathProperties {
  pathLength?: number;
  pathOffset?: number;
  pathSpacing?: number;
}

type CSSValues = { [key: string]: StyleValue | StyleValue[] | Array<StyleValue | null> | ((i: number, total: number) => StyleValue) | object | undefined };

/** A target: values (or keyframe arrays) plus an optional transition. */
export type TargetAndTransition = TransformProperties &
  SVGPathProperties &
  CSSValues & {
    transition?: Transition;
    transitionEnd?: Record<string, StyleValue>;
  };

export type VariantLabels = string | string[];

export type Variant = TargetAndTransition | ((custom: any, current: Record<string, any>, velocity: Record<string, any>) => TargetAndTransition | string);

export type Variants = { [key: string]: Variant };

/** A style prop: CSS values, transform shorthands and motion values. */
export type MotionStyle = { [key: string]: StyleValue | MotionValue<any> } & {
  [K in keyof TransformProperties]?: StyleValue | MotionValue<any>;
};

export interface ViewportOptions {
  root?: { current: Element | null } | Element;
  once?: boolean;
  margin?: string;
  amount?: 'some' | 'all' | number;
}

export interface DragTransition extends Transition {}

export interface BoundingBox {
  top?: number;
  left?: number;
  right?: number;
  bottom?: number;
}

/** The props every motion element takes besides its own attributes. */
export interface MotionProps {
  initial?: boolean | TargetAndTransition | VariantLabels;
  animate?: TargetAndTransition | VariantLabels | LegacyAnimationControls | boolean;
  exit?: TargetAndTransition | VariantLabels;
  transition?: Transition;
  variants?: Variants;
  custom?: any;
  inherit?: boolean;
  style?: MotionStyle | string;
  values?: Record<string, MotionValue>;
  transformTemplate?: (transform: Record<string, string>, generated: string) => string;
  onUpdate?: (latest: Record<string, any>) => void;
  onAnimationStart?: (definition: any) => void;
  onAnimationComplete?: (definition: any) => void;
  whileHover?: TargetAndTransition | VariantLabels;
  whileTap?: TargetAndTransition | VariantLabels;
  whileFocus?: TargetAndTransition | VariantLabels;
  whileDrag?: TargetAndTransition | VariantLabels;
  whileInView?: TargetAndTransition | VariantLabels;
  viewport?: ViewportOptions;
  onViewportEnter?: (entry: IntersectionObserverEntry | null) => void;
  onViewportLeave?: (entry: IntersectionObserverEntry | null) => void;
  onHoverStart?: (event: PointerEvent, info: EventInfo) => void;
  onHoverEnd?: (event: PointerEvent, info: EventInfo) => void;
  onTap?: (event: PointerEvent, info: EventInfo) => void;
  onTapStart?: (event: PointerEvent, info: EventInfo) => void;
  onTapCancel?: (event: PointerEvent, info: EventInfo) => void;
  globalTapTarget?: boolean;
  onPan?: (event: PointerEvent, info: PanInfo) => void;
  onPanStart?: (event: PointerEvent, info: PanInfo) => void;
  onPanEnd?: (event: PointerEvent, info: PanInfo) => void;
  onPanSessionStart?: (event: PointerEvent, info: PanInfo) => void;
  drag?: boolean | 'x' | 'y';
  dragConstraints?: false | BoundingBox | { current: Element | null };
  dragElastic?: boolean | number | BoundingBox;
  dragMomentum?: boolean;
  dragTransition?: DragTransition;
  dragSnapToOrigin?: boolean;
  dragDirectionLock?: boolean;
  dragListener?: boolean;
  dragControls?: DragControls;
  dragPropagation?: boolean;
  onDrag?: (event: PointerEvent, info: PanInfo) => void;
  onDragStart?: (event: PointerEvent, info: PanInfo) => void;
  onDragEnd?: (event: PointerEvent, info: PanInfo) => void;
  onDirectionLock?: (axis: 'x' | 'y') => void;
  onDragTransitionEnd?: () => void;
  onMeasureDragConstraints?: (constraints: BoundingBox) => BoundingBox | void;
  layout?: boolean | 'position' | 'size' | 'preserve-aspect';
  layoutId?: string;
  layoutDependency?: any;
  layoutScroll?: boolean;
  layoutRoot?: boolean;
  onLayoutAnimationStart?: () => void;
  onLayoutAnimationComplete?: () => void;
  onLayoutMeasure?: (layout: any, prevLayout?: any) => void;
  onBeforeLayoutMeasure?: () => void;
}

export interface AnimatePresenceProps {
  children?: any;
  initial?: boolean;
  custom?: any;
  onExitComplete?: () => void;
  mode?: 'sync' | 'wait' | 'popLayout';
  propagate?: boolean;
  anchorX?: 'left' | 'right';
  root?: unknown;
  presenceAffectsLayout?: boolean;
}

export interface MotionConfigProps {
  children?: any;
  transition?: Transition;
  reducedMotion?: 'user' | 'always' | 'never';
  nonce?: string;
  isStatic?: boolean;
  transformPagePoint?: (point: Point) => Point;
}

export interface LayoutGroupProps {
  children?: any;
  id?: string;
  inherit?: boolean | 'id';
}

export interface FeatureBundle {
  readonly __features: string[];
  renderer?: unknown;
}

export interface LazyMotionProps {
  children?: any;
  features: FeatureBundle | (() => Promise<FeatureBundle | { default: FeatureBundle }>);
  strict?: boolean;
}
