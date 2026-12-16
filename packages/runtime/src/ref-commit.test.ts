import { expect, test, vi } from 'vitest';
import { attachOwner, createOwner, setBoundary } from './boundary.js';
import { krateWithOwner } from './effects.js';
import { krateAttachRef, krateRefsBatch, krateRefsCommit, krateRefsFlush, krateRefsHold } from './refs.js';

test('drains a failed commit and retains disconnected refs', () => {
  const later = document.createElement('span');
  const pending = vi.fn();
  const ready = vi.fn();
  const first = new Error('first');
  const second = vi.fn(() => { throw new Error('second'); });
  const releases: (() => void)[] = [];
  try {
    expect(() => krateRefsBatch(() => {
      releases.push(krateAttachRef(document.body, () => { throw first; }, undefined, 'now'));
      releases.push(krateAttachRef(later, pending, undefined, 'now'));
      releases.push(krateAttachRef(document.body, second, undefined, 'now'));
      releases.push(krateAttachRef(document.body, ready, undefined, 'now'));
    })).toThrow(first);
    expect(second).toHaveBeenCalledOnce();
    expect(pending).not.toHaveBeenCalled();
    document.body.append(later);
    krateRefsCommit();
    expect(pending).toHaveBeenCalledWith(later);
    expect(ready).toHaveBeenCalledExactlyOnceWith(document.body);
  } finally {
    later.remove();
    for (const release of releases) release();
  }
});

test('routes errors to the registering component after leaving its scope', () => {
  const caught = vi.fn(() => true);
  const error = new Error('ref');
  const releases: (() => void)[] = [];
  krateRefsBatch(() => {
    krateWithOwner(() => {
      const owner = createOwner('Parent');
      setBoundary(owner, caught);
      attachOwner(owner);
      krateWithOwner(() => {
        releases.push(krateAttachRef(document.body, () => { throw error; }, undefined, 'now'));
      });
    });
  });
  expect(caught).toHaveBeenCalledWith(error, expect.anything(), expect.anything());
  for (const release of releases) release();
});

test('finishes hydration before rethrowing even an undefined error', () => {
  const ready = vi.fn();
  krateRefsHold();
  const missing: unknown = undefined;
  const bad = krateAttachRef(document.body, () => { throw missing; }, undefined, 'defer');
  const good = krateAttachRef(document.body, ready, undefined, 'defer');
  try {
    expect(krateRefsFlush).toThrow();
    expect(ready).toHaveBeenCalledWith(document.body);
  } finally {
    bad();
    good();
  }
});
