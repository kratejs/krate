// @vitest-environment happy-dom
import { describe, expect, it } from 'vitest';
import { adoptValue, h, withVNodes } from './dom';

describe('adopting a textarea', () => {
  const adopt = (html: string, make: () => unknown) => {
    const parent = document.createElement('div');
    parent.innerHTML = html;
    adoptValue(withVNodes(make), { parent, next: parent.firstChild });
    return parent.firstChild as HTMLTextAreaElement;
  };

  it('keeps the default value its props set', () => {
    const el = adopt('<textarea>old</textarea>', () => h('textarea', { name: 'n', defaultValue: 'new' }));
    expect(el.defaultValue).toBe('new');
  });

  it('still takes its text from a child', () => {
    expect(adopt('<textarea>a</textarea>', () => h('textarea', null, 'a')).defaultValue).toBe('a');
  });
});
