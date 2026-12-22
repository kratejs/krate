/** Reads and writes numbers the way a locale does. */
export interface NumberFormat {
  format: (value: number) => string;
  /** The number a text stands for, or null when it is none. */
  parse: (text: string) => number | null;
}

export function numberFormat(locale?: string, options?: Intl.NumberFormatOptions): NumberFormat {
  const nf = new Intl.NumberFormat(locale, options);
  // A plain decimal shows the locale's separators and digits.
  const plain = new Intl.NumberFormat(locale, { useGrouping: true, numberingSystem: nf.resolvedOptions().numberingSystem });
  const parts = plain.formatToParts(-1234567.8);
  const find = (type: string, or: string) => (parts.find((p) => p.type === type) || { value: or }).value;
  const decimal = find('decimal', '.');
  const digits = Array.from({ length: 10 }, (_, i) => new Intl.NumberFormat(locale, { useGrouping: false, numberingSystem: nf.resolvedOptions().numberingSystem }).format(i));
  const percent = nf.resolvedOptions().style === 'percent';

  return {
    format: (value) => nf.format(value),
    parse: (text) => {
      let out = '';
      let negative = false;
      for (const ch of text.trim()) {
        const digit = digits.indexOf(ch);
        if (digit !== -1) out += digit;
        else if (ch >= '0' && ch <= '9') out += ch;
        else if (ch === decimal) out += '.';
        else if (ch === '-' || ch === '−') negative = true;
        // Grouping, currency, units and spaces carry no value.
      }
      if (!/\d/.test(out) || out.split('.').length > 2) return null;
      const value = Number(out) * (negative ? -1 : 1);
      return percent ? Number((value / 100).toPrecision(15)) : value;
    },
  };
}

export interface NumberRange {
  min?: number;
  max?: number;
  step?: number;
}

function places(n: number): number {
  const text = String(n);
  const exp = /e-(\d+)$/.exec(text);
  return exp ? Number(exp[1]) + (text.split('.')[1] || '').replace(/e.*$/, '').length : (text.split('.')[1] || '').length;
}

export function clamp(value: number, range: NumberRange): number {
  let v = value;
  if (range.max !== undefined) v = Math.min(v, range.max);
  if (range.min !== undefined) v = Math.max(v, range.min);
  return v;
}

/**
 * The next value `count` steps away. A value between two steps goes to the next
 * one, as in a native number input, and decimals stay exact (0.1 + 0.2 is 0.3).
 */
export function stepBy(value: number | null, count: number, range: NumberRange): number {
  const step = range.step || 1;
  const base = range.min !== undefined ? range.min : 0;
  if (value === null) return clamp(count < 0 && range.max !== undefined ? range.max : base, range);
  const digits = Math.max(places(step), places(base));
  const steps = Number(((value - base) / step).toFixed(8));
  const at = Number.isInteger(steps) ? steps + count : count > 0 ? Math.floor(steps) + count : Math.ceil(steps) + count;
  return clamp(Number((base + at * step).toFixed(digits)), range);
}
