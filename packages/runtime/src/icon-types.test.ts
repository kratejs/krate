import { describe, expect, it } from 'vitest';
import './jsx-types.js';

// tsc --noEmit -p . typechecks this file, so the props below pin the built-in
// Icon's prop type: size is accepted as a number or a string.
type IconProps = Parameters<typeof Icon>[0];

describe('Icon prop types', () => {
  it('accepts size', () => {
    const a: IconProps = { name: 'tabler:check', size: 20 };
    const b: IconProps = { name: 'tabler:check', size: '1.5em', class: 'i' };
    // @ts-expect-error name is required
    const c: IconProps = { size: 20 };
    expect([a.size, b.size, c.size]).toEqual([20, '1.5em', 20]);
  });
});
