import './virtual-list.css';
import { createEffect, createSignal, onCleanup, onMount } from '@krate/runtime';
import type { NativeDivProps } from '../native';
import { RowHeights, visibleRows } from './heights';

export interface VirtualListHandle {
  scrollToIndex: (index: number, align?: 'start' | 'center' | 'end') => void;
}

/** Other attributes and events go on the scrolling element. */
export interface VirtualListProps<T> extends NativeDivProps {
  items: T[];
  /** Identifies an item, so rows keep their state and height when the list changes. */
  itemKey: (item: T, index: number) => string | number;
  /** Renders one row. */
  children: (item: T, index: number) => any;
  /** Height of the visible part: pixels or a CSS length. Default 400. */
  height?: number | string;
  /** Height assumed for a row until it is measured. Default 40. */
  estimateHeight?: number;
  /** Rows rendered beyond the visible ones on each side. Default 6. */
  overscan?: number;
  /** Accessible name of the list. */
  label: string;
  /** Gets the functions that control the list. */
  onReady?: (handle: VirtualListHandle) => void;
}

/**
 * Scrolling list that renders only the rows in view. Rows may differ in height;
 * they are measured. Each row tells its place in the whole list, the list
 * scrolls with the keyboard, and the row with the focus stays rendered.
 */
export function VirtualList<T>(props: VirtualListProps<T>) {
  const { items: _items, itemKey, children, height, estimateHeight, overscan, label, onReady, onScroll, onKeyDown, style, class: cls, className, ...rest } = props;
  const view = typeof height === 'number' ? height : 400;
  // Counts scrolls and measurements that change what is rendered.
  const [version, setVersion] = createSignal(0);
  let heights: RowHeights | null = null;
  let keys: Array<string | number> = [];
  let shown: number[] = [];
  let root: HTMLElement | null = null;
  let focused: string | number | null = null;
  let observer: ResizeObserver | null = null;

  const extraRows = () => (overscan === undefined ? 6 : overscan);
  const estimate = () => estimateHeight || 40;

  // The rows to render. The server and the first render know no scroll position.
  function rowsAt(_version: number, count: number): number[] {
    if (heights) return shown.filter((i) => i < count);
    const first = Math.min(count, Math.ceil(view / estimate()) + 1 + extraRows());
    return Array.from({ length: first }, (_, i) => i);
  }

  function offset(i: number, _version: number): number {
    return heights ? heights.offset(Math.min(i, heights.count)) : i * estimate();
  }

  function rowElements(): HTMLElement[] {
    return root ? (Array.from(root.querySelectorAll('.krate-virtual-row')) as HTMLElement[]) : [];
  }

  function update(force?: boolean) {
    if (!root || !heights) return;
    const next = visibleRows(heights, root.scrollTop, root.clientHeight, extraRows(), focused === null ? -1 : keys.indexOf(focused));
    if (!force && next.length === shown.length && next.every((v, i) => v === shown[i])) return;
    shown = next;
    setVersion(version() + 1);
    // New rows are measured at once, before they are painted. The observer takes
    // them a frame later: rows added while it reports would make it complain.
    queueMicrotask(() => measure(rowElements()));
    requestAnimationFrame(() => {
      if (observer) rowElements().forEach((el) => observer!.observe(el));
    });
  }

  // Scrolls once the new height of the list is in the page.
  function scrollTo(top: number) {
    if (!root || !heights) return;
    (root.firstElementChild as HTMLElement).style.height = heights.offset(heights.count) + 'px';
    root.scrollTop = top;
  }

  function measure(elements: HTMLElement[]) {
    if (!root || !heights) return;
    const top = root.scrollTop;
    const atEnd = top > 0 && top + root.clientHeight >= heights.offset(heights.count) - 1;
    let above = 0;
    let changed = false;
    for (const el of elements) {
      if (!el.isConnected) {
        if (observer) observer.unobserve(el);
        continue;
      }
      const i = Number(el.getAttribute('data-index'));
      if (i >= heights.count) continue;
      const start = heights.offset(i);
      const diff = heights.set(i, el.offsetHeight);
      if (!diff) continue;
      changed = true;
      if (start < top) above += diff;
    }
    if (!changed) return;
    // Keeps what is in view in place while rows above it find their height.
    if (atEnd) scrollTo(heights.offset(heights.count));
    else if (above) scrollTo(top + above);
    update(true);
  }

  function scrollToIndex(index: number, align?: 'start' | 'center' | 'end') {
    // Rows on the way get their real height only when shown, so go again.
    const go = (left: number) => {
      if (!root || !heights || !heights.count) return;
      const i = Math.max(0, Math.min(index, heights.count - 1));
      const space = root.clientHeight - heights.height(i);
      const top = Math.max(0, heights.offset(i) - (align === 'center' ? space / 2 : align === 'end' ? space : 0));
      if (Math.abs(root.scrollTop - top) > 1) scrollTo(top);
      update();
      if (left) requestAnimationFrame(() => go(left - 1));
    };
    go(3);
  }

  // The browser would scroll to where the estimated heights end.
  function handleKeyDown(e: any) {
    if (onKeyDown) onKeyDown(e);
    if (e.defaultPrevented || e.target !== root || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    if (e.key === 'Home') scrollToIndex(0);
    else if (e.key === 'End') scrollToIndex(Infinity, 'end');
    else return;
    e.preventDefault();
  }

  function handleFocus(e: any) {
    const row = (e.target as Element).closest('.krate-virtual-row');
    focused = row ? keys[Number(row.getAttribute('data-index'))] : null;
  }

  function handleBlur(e: any) {
    if (root && e.relatedTarget && root.contains(e.relatedTarget as Node)) return;
    focused = null;
    update();
  }

  createEffect(() => {
    const next = props.items.map(itemKey);
    if (!heights) heights = new RowHeights(next.length, estimate());
    else if (next.length !== keys.length || next.some((k, i) => k !== keys[i])) {
      const old = new Map(keys.map((k, i) => [k, i] as [string | number, number]));
      heights.rearrange(next.map((k) => old.get(k)));
    } else return;
    keys = next;
    shown = visibleRows(heights, root ? root.scrollTop : 0, root ? root.clientHeight : view, extraRows(), -1);
    queueMicrotask(() => update(true));
  });

  onMount(() => {
    observer = new ResizeObserver((entries) => measure(entries.map((e) => e.target as HTMLElement)));
    const size = new ResizeObserver(() => update());
    if (root) size.observe(root);
    update(true);
    if (onReady) onReady({ scrollToIndex });
    onCleanup(() => {
      observer!.disconnect();
      size.disconnect();
    });
  });

  return (
    <div
      tabIndex={0}
      {...rest}
      class={"krate-virtual-list" + (cls ? " " + cls : "") + (className ? " " + className : "")}
      style={"height:" + (typeof height === "string" ? height : view + "px") + (typeof style === "string" ? ";" + style : "")}
      role="region"
      aria-label={label}
      ref={(el: Element) => { root = el as HTMLElement; }}
      onScroll={(e: any) => { update(); if (onScroll) onScroll(e); }}
      onKeyDown={handleKeyDown}
      onFocus={handleFocus}
      onBlur={handleBlur}
    >
      <div class="krate-virtual-rows" role="list" aria-label={label} style={{ height: offset(props.items.length, version()) + "px" }}>
        {rowsAt(version(), props.items.length).map((i) => (
          <div
            key={itemKey(props.items[i], i)}
            class="krate-virtual-row"
            role="listitem"
            aria-posinset={i + 1}
            aria-setsize={props.items.length}
            data-index={i}
            style={{ transform: "translateY(" + offset(i, version()) + "px)" }}
          >
            {children(props.items[i], i)}
          </div>
        ))}
      </div>
    </div>
  );
}
