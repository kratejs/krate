import { describe, expect, it } from 'vitest';
import { numberFormat, stepBy } from '../src/number-field/number-format';

describe('NumberField', () => {
  it('reads what the locale writes', () => {
    for (const [locale, options, value, text] of [
      ['en-US', undefined, 1234.5, '1,234.5'],
      ['de-DE', { style: 'currency', currency: 'EUR' }, -1234.5, null],
      ['fr-FR', undefined, 1234567.25, null],
      ['en-IN', undefined, 1234567, '12,34,567'],
      ['ar-EG', undefined, 1234.5, null],
      ['sv-SE', undefined, -7.5, null],
      ['en-US', { style: 'percent', maximumFractionDigits: 1 }, 0.125, '12.5%'],
    ] as Array<[string, Intl.NumberFormatOptions | undefined, number, string | null]>) {
      const f = numberFormat(locale, options);
      if (text) expect(f.format(value)).toBe(text);
      expect([locale, f.parse(f.format(value))]).toEqual([locale, value]);
    }
  });

  it('takes no text for a number that is none', () => {
    const f = numberFormat('en-US');
    expect([f.parse(''), f.parse('abc'), f.parse('1.2.3'), f.parse('-')]).toEqual([null, null, null, null]);
  });

  it('steps exactly, from the minimum, inside the range', () => {
    expect(stepBy(0.1, 2, { step: 0.1 })).toBe(0.3);
    expect(stepBy(3, 1, { min: 1, step: 3 })).toBe(4);
    expect(stepBy(5, -1, { min: 1, step: 3 })).toBe(4);
    expect(stepBy(9, 10, { max: 10 })).toBe(10);
    expect(stepBy(null, 1, { min: 2 })).toBe(2);
    expect(stepBy(null, -1, { max: 8 })).toBe(8);
  });
});
