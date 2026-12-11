import { describe, expect, it } from 'vitest';
import { krateCurrentRoute } from './navigation.js';

describe('krateCurrentRoute', () => {
  it('reads the URL outside render with a stable identity', () => {
    history.pushState({}, '', '/store/x?q=abc');
    const a = krateCurrentRoute();
    expect(a.pathname).toBe('/store/x');
    expect(a.search).toBe('q=abc');
    expect(krateCurrentRoute()).toBe(a);
    expect(krateCurrentRoute().params).toBe(a.params);
  });
});
