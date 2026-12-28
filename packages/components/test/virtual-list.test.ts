import { describe, expect, it } from 'vitest';
import { RowHeights, visibleRows } from '../src/virtual-list/heights';

describe('VirtualList', () => {
  it('adds measured heights to the estimates', () => {
    const rows = new RowHeights(100, 20);
    expect(rows.offset(100)).toBe(2000);
    expect(rows.set(3, 50)).toBe(30);
    expect([rows.offset(3), rows.offset(4), rows.offset(100)]).toEqual([60, 110, 2030]);
    expect([rows.at(0), rows.at(59), rows.at(60), rows.at(109), rows.at(110), rows.at(9999)]).toEqual([0, 2, 3, 3, 4, 99]);
  });

  it('renders the rows in view with extra ones, and the focused one', () => {
    const rows = new RowHeights(1000, 10);
    expect(visibleRows(rows, 0, 30, 1, -1)).toEqual([0, 1, 2, 3, 4]);
    expect(visibleRows(rows, 500, 20, 1, 7)).toEqual([7, 49, 50, 51, 52, 53]);
    expect(visibleRows(rows, 0, 10, 0, 900)).toEqual([0, 1, 900]);
    expect(visibleRows(rows, 99999, 20, 0, -1)).toEqual([999]);
    expect(visibleRows(new RowHeights(0, 10), 0, 30, 1, 5)).toEqual([]);
  });

  it('keeps heights with their items when the list changes', () => {
    const rows = new RowHeights(3, 10);
    rows.set(2, 40);
    rows.rearrange([2, undefined, 0]);
    expect([rows.offset(1), rows.offset(2), rows.offset(3)]).toEqual([40, 50, 60]);
  });

  it('is quick for many rows', () => {
    const rows = new RowHeights(100_000, 10);
    const start = performance.now();
    for (let i = 0; i < 100; i++) {
      rows.set(i, 20 + i);
      visibleRows(rows, i * 5000, 600, 5, -1);
    }
    // Takes milliseconds. The limit is far away, for busy machines.
    expect(performance.now() - start).toBeLessThan(20_000);
  });
});
