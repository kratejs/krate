export interface AnchorRect { left: number; right: number; top: number; bottom: number }
export interface PopupSize { width: number; height: number }
export type Side = 'top' | 'right' | 'bottom' | 'left';
export interface PositionOptions {
  side?: Side;
  align?: 'start' | 'center' | 'end';
  sideOffset?: number;
  alignOffset?: number;
  arrowPadding?: number;
  avoidCollisions?: boolean;
  collisionBoundary?: Element | Element[];
  collisionPadding?: number | Partial<Record<Side, number>>;
  sticky?: 'partial' | 'always';
  hideWhenDetached?: boolean;
  updatePositionStrategy?: 'always' | 'optimized';
  onPlaced?: () => void;
}

const opposite = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' } as const;

export function computePosition(anchor: AnchorRect, popup: PopupSize, bounds: AnchorRect, rtl: boolean, options: PositionOptions) {
  const pad = options.collisionPadding ?? 8;
  const inset = (side: Side) => typeof pad === 'number' ? pad : pad[side] ?? 0;
  const left = bounds.left + inset('left'), right = bounds.right - inset('right');
  const top = bounds.top + inset('top'), bottom = bounds.bottom - inset('bottom');
  const gap = options.sideOffset ?? 4;
  const space = { left: anchor.left - left, right: right - anchor.right, top: anchor.top - top, bottom: bottom - anchor.bottom };
  let side = options.side || 'bottom';
  const vertical = side === 'bottom' || side === 'top';
  const size = vertical ? popup.height : popup.width;
  const flip = opposite[side];
  if (options.avoidCollisions !== false && space[side] < size + gap && space[flip] > space[side]) side = flip;
  const align = options.align || 'start';
  const fraction = align === 'center' ? 0.5 : align === 'end' ? 1 : 0;
  const offset = options.alignOffset || 0;
  let x = vertical ? anchor.left + (anchor.right - anchor.left - popup.width) * (rtl ? 1 - fraction : fraction) + (rtl ? -offset : offset)
    : side === 'left' ? anchor.left - popup.width - gap : anchor.right + gap;
  let y = !vertical ? anchor.top + (anchor.bottom - anchor.top - popup.height) * fraction + offset
    : side === 'top' ? anchor.top - popup.height - gap : anchor.bottom + gap;
  if (options.avoidCollisions !== false) {
    x = Math.max(left, Math.min(x, right - popup.width));
    y = Math.max(top, Math.min(y, bottom - popup.height));
    if (options.sticky === 'partial') {
      if (vertical) x = Math.max(anchor.left - popup.width, Math.min(x, anchor.right));
      else y = Math.max(anchor.top - popup.height, Math.min(y, anchor.bottom));
    }
  }
  return { x, y, side };
}

export function placeOverlay(anchor: AnchorRect, popup: PopupSize, viewport: PopupSize, rtl = false, gap = 4, padding = 8) {
  return computePosition(anchor, popup, { left: 0, top: 0, right: viewport.width, bottom: viewport.height }, rtl, { sideOffset: gap, collisionPadding: padding });
}

export function positionOverlay(anchor: HTMLElement, popup: HTMLElement, point?: { x: number; y: number }, options: PositionOptions = {}) {
  const original = popup.style.cssText;
  const arrow = popup.querySelector<HTMLElement>('[data-krate-arrow]');
  const arrowStyle = arrow?.style.cssText;
  const boundaries = options.collisionBoundary ? [options.collisionBoundary].flat() : [];
  const doc = popup.ownerDocument.documentElement;
  const prefix = popup.dataset.floating || 'popover';
  let raf = 0;
  function update() {
    const rect = point ? { left: point.x, right: point.x, top: point.y, bottom: point.y } : anchor.getBoundingClientRect();
    const bounds = { left: 0, top: 0, right: doc.clientWidth, bottom: doc.clientHeight };
    for (const boundary of boundaries) {
      const r = boundary.getBoundingClientRect();
      bounds.left = Math.max(bounds.left, r.left);
      bounds.top = Math.max(bounds.top, r.top);
      bounds.right = Math.min(bounds.right, r.right);
      bounds.bottom = Math.min(bounds.bottom, r.bottom);
    }
    const size = popup.getBoundingClientRect();
    const { x, y, side } = computePosition(rect, size, bounds, getComputedStyle(anchor).direction === 'rtl',
      { sideOffset: point ? 0 : 4, ...options });
    popup.dataset.side = side;
    popup.dataset.align = options.align || 'start';
    popup.style.left = x + 'px';
    popup.style.top = y + 'px';
    if (options.hideWhenDetached) popup.style.visibility = !anchor.isConnected || rect.bottom < bounds.top || rect.top > bounds.bottom || rect.right < bounds.left || rect.left > bounds.right ? 'hidden' : 'visible';
    const vertical = side === 'bottom' || side === 'top';
    const padding = options.arrowPadding ?? 0;
    const center = vertical ? (rect.left + rect.right) / 2 - x : (rect.top + rect.bottom) / 2 - y;
    const at = Math.max(padding, Math.min(center, (vertical ? size.width : size.height) - padding)) + 'px';
    const origin = vertical ? at + ' ' + opposite[side] : opposite[side] + ' ' + at;
    const variable = (key: string, value: string) => popup.style.setProperty('--krate-' + prefix + '-' + key, value);
    variable('trigger-width', rect.right - rect.left + 'px');
    variable('trigger-height', rect.bottom - rect.top + 'px');
    variable('content-available-width', Math.max(0, bounds.right - bounds.left) + 'px');
    variable('content-available-height', Math.max(0, bounds.bottom - bounds.top) + 'px');
    variable('content-transform-origin', origin);
    if (arrow) {
      arrow.style.position = 'absolute';
      arrow.style.inset = 'auto';
      arrow.style[opposite[side]] = '100%';
      arrow.style[vertical ? 'left' : 'top'] = at;
      arrow.style.transform = vertical ? 'translateX(-50%)' : 'translateY(-50%)';
      arrow.dataset.side = side;
    }
  }
  Object.assign(popup.style, { position: 'fixed', inset: 'auto', maxWidth: 'calc(100vw - 16px)', maxHeight: 'calc(100vh - 16px)', boxSizing: 'border-box' });
  if (!arrow) popup.style.overflow = 'auto';
  if (!point && prefix === 'select') popup.style.minWidth = Math.min(anchor.getBoundingClientRect().width, Math.max(0, innerWidth - 16)) + 'px';
  update();
  options.onPlaced?.();
  const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(update) : null;
  for (const el of [popup, anchor, ...boundaries]) observer?.observe(el);
  function frame() { update(); raf = requestAnimationFrame(frame); }
  if (options.updatePositionStrategy === 'always') raf = requestAnimationFrame(frame);
  window.addEventListener('resize', update);
  window.addEventListener('scroll', update, true);
  return () => {
    observer?.disconnect();
    cancelAnimationFrame(raf);
    window.removeEventListener('resize', update);
    window.removeEventListener('scroll', update, true);
    popup.style.cssText = original;
    if (arrow) arrow.style.cssText = arrowStyle || '';
    delete popup.dataset.side;
    delete popup.dataset.align;
  };
}
