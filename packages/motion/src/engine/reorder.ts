// Reorder.Group / Reorder.Item: items are dragged on one axis; when an item
// passes the middle of its neighbour the group calls onReorder with the new
// order, and layout animations move the others. Ported from framer-motion
// (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import type { Box } from './drag.js';
import { mixNumber, moveItem } from './utils.js';

export interface ItemData<T> {
  value: T;
  layout: { min: number; max: number };
}

export interface ReorderContext<T> {
  axis: 'x' | 'y';
  registerItem(value: T, layout: Box): void;
  updateOrder(value: T, offset: number, velocity: number): void;
}

export function checkReorder<T>(order: ItemData<T>[], value: T, offset: number, velocity: number): ItemData<T>[] {
  if (!velocity) return order;
  const index = order.findIndex((item) => item.value === value);
  if (index === -1) return order;
  const step = velocity > 0 ? 1 : -1;
  const next = order[index + step];
  if (!next) return order;
  const item = order[index];
  const nextCenter = mixNumber(next.layout.min, next.layout.max, 0.5);
  if ((step === 1 && item.layout.max + offset > nextCenter) || (step === -1 && item.layout.min + offset < nextCenter)) {
    return moveItem(order, index, index + step);
  }
  return order;
}

/** The context a Reorder.Group gives its items. `getProps` returns its live props. */
export function createReorderGroup<T>(getProps: () => { axis?: 'x' | 'y'; values: T[]; onReorder: (values: T[]) => void }): ReorderContext<T> {
  let order: ItemData<T>[] = [];
  let reordered = false;
  const ctx: ReorderContext<T> = {
    get axis() {
      return getProps().axis || 'y';
    },
    registerItem(value, layout) {
      const axis = ctx.axis;
      const idx = order.findIndex((e) => value === e.value);
      if (idx !== -1) order[idx].layout = layout[axis];
      else order.push({ value, layout: layout[axis] });
      const values = getProps().values;
      order.sort((a, b) => values.indexOf(a.value) - values.indexOf(b.value));
    },
    updateOrder(value, offset, velocity) {
      if (reordered) return;
      const next = checkReorder(order, value, offset, velocity);
      if (order !== next) {
        reordered = true;
        const { values, onReorder } = getProps();
        onReorder(next.map((e) => e.value).filter((v) => values.indexOf(v) !== -1));
        queueMicrotask(() => {
          reordered = false;
        });
      }
    },
  };
  return ctx;
}
