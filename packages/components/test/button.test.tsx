import { describe, expect, it, vi } from 'vitest';
import { Button } from '../src/button/button';

const button = (node: unknown): HTMLButtonElement => {
  document.body.innerHTML = '<form></form>';
  document.querySelector('form')!.append(node as Node);
  return document.querySelector('button')!;
};

describe('Button loading', () => {
  it('is busy, keeps its name and swallows clicks and submits', () => {
    const onClick = vi.fn();
    const onSubmit = vi.fn((e: Event) => e.preventDefault());
    const el = button(<Button type="submit" loading onClick={onClick}>Save</Button>);
    document.querySelector('form')!.addEventListener('submit', onSubmit);
    expect(el.getAttribute('aria-busy')).toBe('true');
    expect(el.getAttribute('aria-disabled')).toBe('true');
    expect(el.disabled).toBe(false);
    expect(el.textContent).toBe('Save');
    el.click();
    expect(onClick).not.toHaveBeenCalled();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('works as a normal button when loading is false', () => {
    const onClick = vi.fn();
    const el = button(<Button loading={false} onClick={onClick}>Save</Button>);
    expect(el.hasAttribute('aria-busy')).toBe(false);
    expect(el.hasAttribute('aria-disabled')).toBe(false);
    el.click();
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});
