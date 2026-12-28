import { describe, expect, it } from 'vitest';
import { reloadAction } from './reload-only';

describe('reloadAction', () => {
  it('reloads when a rebuild touched the page', () => {
    const state = { connected: false };
    expect(reloadAction({ type: 'reload' }, '/tasks/3', '', state)).toBe('reload');
    expect(reloadAction({ type: 'reload', pages: ['/tasks/[id]'] }, '/tasks/3', '', state)).toBe('reload');
    expect(reloadAction({ type: 'reload', pages: ['/404'] }, '/tasks/3', '', state)).toBe('reload');
  });

  it('keeps a page a rebuild did not touch', () => {
    const state = { connected: false };
    expect(reloadAction({ type: 'reload', pages: ['/about'] }, '/tasks/3', '', state)).toBe('ignore');
    expect(reloadAction({ type: 'reload', pages: ['/__krate_clear'] }, '/', '', state)).toBe('ignore');
  });

  it('reloads when the shell came back', () => {
    const state = { connected: false };
    expect(reloadAction({ type: 'connected' }, '/', '', state)).toBe('ignore');
    expect(reloadAction({ type: 'connected' }, '/', '', state)).toBe('reload');
  });

  it('ignores what is not a reload', () => {
    const state = { connected: false };
    expect(reloadAction({ type: 'build-start' }, '/', '', state)).toBe('ignore');
    expect(reloadAction(null, '/', '', state)).toBe('ignore');
    expect(reloadAction('reload', '/', '', state)).toBe('ignore');
  });
});

describe('reloadAction with style sheets', () => {
  it('swaps the styles of a page a CSS-only rebuild touched', () => {
    const state = { connected: false };
    expect(reloadAction({ type: 'reload', cssOnly: true }, '/', '', state)).toBe('styles');
    expect(reloadAction({ type: 'reload', cssOnly: true, pages: ['/tasks/[id]'] }, '/tasks/3', '', state)).toBe('styles');
    expect(reloadAction({ type: 'reload', cssOnly: true, pages: ['/about'] }, '/', '', state)).toBe('ignore');
    expect(reloadAction({ type: 'reload', cssOnly: false }, '/', '', state)).toBe('reload');
  });
});
