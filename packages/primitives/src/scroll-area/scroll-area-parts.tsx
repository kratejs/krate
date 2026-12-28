import { createEffect, createContext, createSignal, onCleanup, onMount, Slot } from '@krate/runtime';
import { composeRefs, type Direction, type Orientation, type PartProps } from '../foundation/core';
import type { ScrollAreaProps } from './scroll-area';

interface ScrollAreaContextValue {
  type: 'auto' | 'always' | 'scroll' | 'hover';
  scrollHideDelay: number;
  dir?: Direction;
  viewportRef: { current: HTMLElement | null };
  hovered: () => boolean;
}

const ScrollAreaCtx = createContext<ScrollAreaContextValue | null>(null);
const ScrollbarCtx = createContext<{ orientation: Orientation; thumbSize: () => number; thumbOffset: () => number } | null>(null);

export function CompoundScrollArea(props: ScrollAreaProps) {
  const orientation = props.orientation || 'vertical';
  const [hovered, setHovered] = createSignal(false);
  const viewportRef = { current: null as HTMLElement | null };
  const ctx: ScrollAreaContextValue = {
    type: props.type || 'hover',
    scrollHideDelay: props.scrollHideDelay ?? 600,
    dir: props.dir,
    viewportRef,
    hovered,
  };
  const cls =
    'krate-scroll-area krate-scroll-area-' +
    orientation +
    (props.class ? ' ' + props.class : '') +
    (props.className ? ' ' + props.className : '');
  const attrs = {
    class: cls,
    id: props.id,
    dir: props.dir,
    role: 'region',
    'aria-label': props.label || 'Scrollable content',
    style: props.maxHeight ? 'max-height:' + props.maxHeight : undefined,
    onPointerEnter: () => setHovered(true),
    onPointerLeave: () => setHovered(false),
  };
  return (
    <ScrollAreaCtx.Provider value={ctx}>
      {props.asChild ? <Slot {...attrs}>{props.children}</Slot> : <div {...attrs}>{props.children}</div>}
    </ScrollAreaCtx.Provider>
  );
}

export function ScrollAreaViewport(props: PartProps) {
  const ctx = ScrollAreaCtx.use();
  const { asChild, class: cls, className, ref, children, ...rest } = props;
  const mergedRef = composeRefs(ref, (node: Element | null) => {
    if (ctx) ctx.viewportRef.current = node as HTMLElement | null;
  });
  const fullClass = "krate-scroll-area-viewport" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = { ...rest, ref: mergedRef, class: fullClass, 'data-krate-scroll-viewport': '', tabIndex: 0 };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export interface ScrollAreaScrollbarProps extends PartProps {
  orientation?: Orientation;
  forceMount?: boolean;
}

export function ScrollAreaScrollbar(props: ScrollAreaScrollbarProps) {
  const ctx = ScrollAreaCtx.use();
  const { asChild, orientation = 'vertical', forceMount, class: cls, className, ref, children, ...rest } = props;
  const [visible, setVisible] = createSignal(ctx?.type === 'always');
  const [thumbSize, setThumbSize] = createSignal(30);
  const [thumbOffset, setThumbOffset] = createSignal(0);
  let barEl: HTMLElement | null = null;
  let hideTimer: ReturnType<typeof setTimeout> | undefined;

  onMount(() => {
    const vp =
      ctx?.viewportRef.current ||
      barEl?.parentElement?.querySelector<HTMLElement>('[data-krate-scroll-viewport]') ||
      barEl?.parentElement;
    if (!vp) return;
    function sync() {
      if (!vp) return;
      const vertical = orientation === 'vertical';
      const total = vertical ? vp.scrollHeight : vp.scrollWidth;
      const view = vertical ? vp.clientHeight : vp.clientWidth;
      const scroll = vertical ? vp.scrollTop : vp.scrollLeft;
      const overflows = total > view + 1;
      const ratio = total > 0 ? Math.min(1, view / total) : 1;
      setThumbSize(Math.max(10, ratio * 100));
      const maxScroll = Math.max(1, total - view);
      setThumbOffset((scroll / maxScroll) * (100 - Math.max(10, ratio * 100)));
      const mode = ctx?.type || 'auto';
      if (mode === 'always') setVisible(true);
      else if (mode === 'auto') setVisible(overflows);
      else if (mode === 'hover') setVisible(overflows && Boolean(ctx?.hovered()));
    }
    function onScroll() {
      sync();
      if (ctx?.type === 'scroll' || ctx?.type === 'hover') {
        setVisible(true);
        if (hideTimer !== undefined) clearTimeout(hideTimer);
        hideTimer = setTimeout(() => setVisible(false), ctx.scrollHideDelay);
      }
    }
    createEffect(sync);
    vp.addEventListener('scroll', onScroll, { passive: true });
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(sync) : null;
    observer?.observe(vp);
    for (const child of vp.children) observer?.observe(child);
    onCleanup(() => {
      if (hideTimer !== undefined) clearTimeout(hideTimer);
      vp.removeEventListener('scroll', onScroll);
      observer?.disconnect();
    });
  });

  const mergedRef = composeRefs(ref, (node: Element | null) => {
    barEl = node as HTMLElement | null;
  });
  const fullClass =
    'krate-scroll-area-scrollbar krate-scroll-area-scrollbar-' +
    orientation +
    (cls ? ' ' + cls : '') +
    (className ? ' ' + className : '');
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    'data-orientation': orientation,
    'data-state': visible() ? 'visible' : 'hidden',
    hidden: !visible() && !forceMount ? true : undefined,
  };
  return (
    <ScrollbarCtx.Provider value={{ orientation, thumbSize, thumbOffset }}>
      {asChild ? <Slot {...attrs}>{children}</Slot> : <div {...attrs}>{children}</div>}
    </ScrollbarCtx.Provider>
  );
}

export function ScrollAreaThumb(props: PartProps) {
  const area = ScrollAreaCtx.use();
  const bar = ScrollbarCtx.use();
  const { asChild, class: cls, className, style, onPointerDown, ref, children, ...rest } = props;
  let thumbEl: HTMLElement | null = null;

  function handlePointerDown(e: PointerEvent) {
    (onPointerDown as any)?.(e);
    if (e.defaultPrevented || !e.isPrimary || e.button !== 0 || !thumbEl) return;
    const vp = area?.viewportRef.current || thumbEl?.closest('.krate-scroll-area')?.querySelector<HTMLElement>('[data-krate-scroll-viewport]');
    const track = thumbEl?.parentElement;
    if (!vp || !track) return;
    e.preventDefault();
    const vertical = (bar?.orientation || 'vertical') === 'vertical';
    const startPos = vertical ? e.clientY : e.clientX;
    const startScroll = vertical ? vp.scrollTop : vp.scrollLeft;
    const thumb = thumbEl;
    thumb.setPointerCapture(e.pointerId);
    const trackLen = vertical ? track.clientHeight - thumb.offsetHeight : track.clientWidth - thumb.offsetWidth;
    const scrollRange = vertical ? vp.scrollHeight - vp.clientHeight : vp.scrollWidth - vp.clientWidth;
    function onMove(ev: PointerEvent) {
      if (ev.pointerId !== e.pointerId || trackLen <= 0 || scrollRange <= 0) return;
      const delta = (vertical ? ev.clientY : ev.clientX) - startPos;
      const next = startScroll + (delta / trackLen) * scrollRange;
      if (vertical) vp!.scrollTop = next;
      else vp!.scrollLeft = next;
    }
    function onUp(ev: PointerEvent) {
      if (ev.pointerId !== e.pointerId) return;
      thumb.removeEventListener('pointermove', onMove);
      thumb.removeEventListener('pointerup', onUp);
      thumb.removeEventListener('lostpointercapture', onUp);
    }
    thumb.addEventListener('pointermove', onMove);
    thumb.addEventListener('pointerup', onUp);
    thumb.addEventListener('lostpointercapture', onUp);
  }

  const thumbStyle = () => {
    if (!bar) return style;
    const geom: Record<string, string> =
      bar.orientation === 'vertical'
        ? { height: bar.thumbSize() + '%', transform: `translateY(${100 * bar.thumbOffset() / bar.thumbSize()}%)` }
        : { width: bar.thumbSize() + '%', transform: `translateX(${100 * bar.thumbOffset() / bar.thumbSize()}%)` };
    return typeof style === 'object' ? { ...geom, ...style } : geom;
  };
  const mergedRef = composeRefs(ref, (node: Element | null) => {
    thumbEl = node as HTMLElement | null;
  });
  const fullClass = "krate-scroll-area-thumb" + (cls ? " " + cls : "") + (className ? " " + className : "");
  const attrs = {
    ...rest,
    ref: mergedRef,
    class: fullClass,
    'data-orientation': bar?.orientation || 'vertical',
    style: thumbStyle(),
    onPointerDown: handlePointerDown,
  };
  if (asChild) return <Slot {...attrs}>{children}</Slot>;
  return <div {...attrs}>{children}</div>;
}

export function ScrollAreaCorner(props: PartProps) {
  const { asChild, class: cls, className, children, ...rest } = props;
  const fullClass = "krate-scroll-area-corner" + (cls ? " " + cls : "") + (className ? " " + className : "");
  if (asChild) return <Slot {...rest} class={fullClass}>{children}</Slot>;
  return <div {...rest} class={fullClass}>{children}</div>;
}
