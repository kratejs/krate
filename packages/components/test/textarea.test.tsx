import { describe, expect, it } from 'vitest';
import { Textarea } from '../src/textarea/textarea';

const show = (node: unknown): HTMLElement => {
  document.body.innerHTML = '';
  document.body.append(node as Node);
  return document.body.firstElementChild as HTMLElement;
};

describe('Textarea', () => {
  it('is a bare textarea without the options', () => {
    expect(show(<Textarea />).tagName).toBe('TEXTAREA');
  });

  it('autoGrow sets its limits and keeps the attributes on the field', () => {
    const root = show(<Textarea autoGrow rows={2} maxRows={6} name="bio" class="mine" />);
    const el = root.querySelector('textarea')!;
    expect(root.getAttribute('style')!.replace(/\s/g, '')).toContain('--krate-rows:2;--krate-max-rows:6');
    expect(el.className).toBe('krate-textarea krate-textarea-grow mine');
    expect(el.name).toBe('bio');
    expect(root.querySelector('.krate-textarea-count')).toBeNull();
  });

  it('showCount starts from the value and describes the limit', () => {
    const root = show(<Textarea showCount maxLength={10} defaultValue="abc" aria-describedby="hint" />);
    const el = root.querySelector('textarea')!;
    expect(root.querySelector('.krate-textarea-count')!.textContent).toBe('3 / 10');
    const [hint, own] = el.getAttribute('aria-describedby')!.split(' ');
    expect(hint).toBe('hint');
    expect(document.getElementById(own)!.textContent).toBe('10 of 10 characters left');
    expect(root.querySelector('[role=status]')!.textContent).toBe('');
  });
});
