// The gesture features: whileHover/onHover*, whileTap/onTap*, whileFocus and
// whileInView/onViewport*. Loaded only by elements that use these props.
// Ported from framer-motion (MIT, Copyright (c) 2018 Framer B.V.), see
// NOTICE.

import { frame } from './frameloop.js';
import { addDomEvent, extractEventInfo, hover, observeIntersection, press } from './gestures.js';
import { Feature, type FeatureDefinition, type MotionNode } from './node.js';

function handleHover(node: MotionNode, event: PointerEvent, lifecycle: 'Start' | 'End'): void {
  const { props } = node;
  if (node.animationState && props.whileHover) void node.animationState.setActive('whileHover', lifecycle === 'Start');
  const cb = props['onHover' + lifecycle];
  if (cb) frame.postRender(() => cb(event, extractEventInfo(event)));
}

class HoverGesture extends Feature {
  private cancel?: () => void;
  mount(): void {
    const el = this.node.current;
    if (!el) return;
    this.cancel = hover(el, (_el, start) => {
      handleHover(this.node, start, 'Start');
      return (end) => handleHover(this.node, end, 'End');
    });
  }
  unmount(): void {
    this.cancel?.();
  }
}

function handlePress(node: MotionNode, event: PointerEvent, lifecycle: 'Start' | 'End' | 'Cancel'): void {
  const { props } = node;
  if (typeof HTMLButtonElement !== 'undefined' && node.current instanceof HTMLButtonElement && node.current.disabled) return;
  if (node.animationState && props.whileTap) void node.animationState.setActive('whileTap', lifecycle === 'Start');
  const cb = props['onTap' + (lifecycle === 'End' ? '' : lifecycle)];
  if (cb) frame.postRender(() => cb(event, extractEventInfo(event)));
}

class PressGesture extends Feature {
  private cancel?: () => void;
  mount(): void {
    const el = this.node.current;
    if (!el) return;
    this.cancel = press(
      el,
      (_el, start) => {
        handlePress(this.node, start, 'Start');
        return (end, { success }) => handlePress(this.node, end, success ? 'End' : 'Cancel');
      },
      { useGlobalTarget: this.node.props.globalTapTarget },
    );
  }
  unmount(): void {
    this.cancel?.();
  }
}

class FocusGesture extends Feature {
  private isActive = false;
  private cancel?: () => void;
  mount(): void {
    const el = this.node.current;
    if (!el) return;
    const offFocus = addDomEvent(el, 'focus', () => {
      let visible = false;
      try {
        visible = el.matches(':focus-visible');
      } catch {
        visible = true;
      }
      if (!visible || !this.node.animationState) return;
      void this.node.animationState.setActive('whileFocus', true);
      this.isActive = true;
    });
    const offBlur = addDomEvent(el, 'blur', () => {
      if (!this.isActive || !this.node.animationState) return;
      void this.node.animationState.setActive('whileFocus', false);
      this.isActive = false;
    });
    this.cancel = () => {
      offFocus();
      offBlur();
    };
  }
  unmount(): void {
    this.cancel?.();
  }
}

class InViewFeature extends Feature {
  private hasEnteredView = false;
  private isInView = false;
  private stop?: () => void;
  private start(): void {
    this.stop?.();
    const { viewport = {} } = this.node.getProps();
    const { root, margin: rootMargin, amount = 'some', once } = viewport;
    if (typeof IntersectionObserver === 'undefined' || !this.node.current) return;
    this.stop = observeIntersection(
      this.node.current,
      { root: root ? root.current ?? root : undefined, rootMargin, threshold: typeof amount === 'number' ? amount : amount === 'all' ? 1 : 0 },
      (entry) => {
        const { isIntersecting } = entry;
        if (this.isInView === isIntersecting) return;
        this.isInView = isIntersecting;
        if (once && !isIntersecting && this.hasEnteredView) return;
        if (isIntersecting) this.hasEnteredView = true;
        if (this.node.animationState) void this.node.animationState.setActive('whileInView', isIntersecting);
        const { onViewportEnter, onViewportLeave } = this.node.getProps();
        const cb = isIntersecting ? onViewportEnter : onViewportLeave;
        if (cb) cb(entry);
      },
    );
  }
  mount(): void {
    this.start();
  }
  update(): void {
    const { props, prevProps } = this.node;
    const v = props.viewport || {};
    const p = (prevProps && prevProps.viewport) || {};
    if (['amount', 'margin', 'root'].some((k) => v[k] !== p[k])) this.start();
  }
  unmount(): void {
    this.stop?.();
  }
}

/** The gesture features. */
export const gestureFeatures: Record<string, FeatureDefinition> = {
  hover: { isEnabled: (p) => !!(p.whileHover || p.onHoverStart || p.onHoverEnd), Feature: HoverGesture },
  tap: { isEnabled: (p) => !!(p.whileTap || p.onTap || p.onTapStart || p.onTapCancel), Feature: PressGesture },
  focus: { isEnabled: (p) => !!p.whileFocus, Feature: FocusGesture },
  inView: { isEnabled: (p) => !!(p.whileInView || p.onViewportEnter || p.onViewportLeave), Feature: InViewFeature },
};
