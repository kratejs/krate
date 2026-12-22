/**
 * Heights of the rows of a virtual list: measured where known, the estimate
 * elsewhere. Offsets are kept as running sums and made again from the first
 * changed row on.
 */
export class RowHeights {
  private heights: number[];
  private sums: number[];
  private valid = 0;

  constructor(count: number, private estimate: number) {
    this.heights = new Array(count);
    this.sums = new Array(count + 1);
    this.sums[0] = 0;
  }

  get count(): number {
    return this.heights.length;
  }

  height(i: number): number {
    const h = this.heights[i];
    return h === undefined ? this.estimate : h;
  }

  /** Records a measured height and returns the difference to the old one. */
  set(i: number, height: number): number {
    const diff = height - this.height(i);
    this.heights[i] = height;
    if (diff) this.valid = Math.min(this.valid, i);
    return diff;
  }

  /** Top of row `i`; `count` gives the height of the whole list. */
  offset(i: number): number {
    while (this.valid < i) {
      this.sums[this.valid + 1] = this.sums[this.valid] + this.height(this.valid);
      this.valid++;
    }
    return this.sums[i];
  }

  /** The row at a distance from the top. */
  at(y: number): number {
    let lo = 0;
    let hi = Math.max(0, this.count - 1);
    this.offset(this.count);
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (this.sums[mid] <= y) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }

  /** New rows in new places, with the heights of the ones that stay. */
  rearrange(from: Array<number | undefined>): void {
    this.heights = from.map((i) => (i === undefined ? undefined : this.heights[i])) as number[];
    this.sums = new Array(from.length + 1);
    this.sums[0] = 0;
    this.valid = 0;
  }
}

/** Rows to render for a scroll position, with some extra on both sides. */
export function visibleRows(rows: RowHeights, top: number, view: number, extra: number, keep: number): number[] {
  if (!rows.count) return [];
  const start = Math.max(0, rows.at(top) - extra);
  const end = Math.min(rows.count - 1, rows.at(top + view) + extra);
  const out: number[] = [];
  // The row with the focus stays, or the focus would be lost with it.
  if (keep >= 0 && keep < start) out.push(keep);
  for (let i = start; i <= end; i++) out.push(i);
  if (keep > end && keep < rows.count) out.push(keep);
  return out;
}
