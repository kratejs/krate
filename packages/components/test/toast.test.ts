import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { toast } from '../src/toast/toast-api';

const shown = () => Array.from(document.querySelectorAll('.krate-toast'), (e) => e.querySelector('.krate-toast-title')!.textContent);
const hide = (hidden: boolean) => {
  Object.defineProperty(document, 'hidden', { value: hidden, configurable: true });
  document.dispatchEvent(new Event('visibilitychange'));
};

describe('toast()', () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => {
    toast.dismiss();
    toast.configure({ limit: 3 });
    vi.runAllTimers();
    vi.useRealTimers();
  });

  it('runs the action and closes, unless the action prevents it', () => {
    const undo = vi.fn();
    const t = toast({ title: 'Deleted', action: { label: 'Undo', onClick: undo } });
    (document.querySelector('.krate-toast-action') as HTMLElement).click();
    expect(undo).toHaveBeenCalledTimes(1);
    expect(document.getElementById(t.id)).toBeNull();
    toast({ title: 'Failed', action: { label: 'Retry', onClick: (e) => e.preventDefault() } });
    (document.querySelector('.krate-toast-action') as HTMLElement).click();
    expect(shown()).toEqual(['Failed']);
  });

  it('changes a toast in place by id and starts its time again', () => {
    toast({ id: 'save', title: 'Saving', duration: 1000 });
    const el = document.getElementById('save');
    vi.advanceTimersByTime(900);
    toast({ id: 'save', title: 'Saved', variant: 'success', duration: 1000 });
    expect(document.getElementById('save')).toBe(el);
    expect(el!.getAttribute('data-variant')).toBe('success');
    vi.advanceTimersByTime(900);
    expect(shown()).toEqual(['Saved']);
    vi.advanceTimersByTime(200);
    expect(shown()).toEqual([]);
  });

  it('pauses while hovered, focused or in a hidden tab, and keeps the time left', () => {
    const t = toast({ title: 'A', duration: 1000 });
    const region = document.querySelector('.krate-toaster')!;
    const close = document.getElementById(t.id)!.querySelector('button')!;
    vi.advanceTimersByTime(600);
    region.dispatchEvent(new Event('pointerenter'));
    vi.advanceTimersByTime(5000);
    region.dispatchEvent(new Event('pointerleave'));
    vi.advanceTimersByTime(300);
    close.focus();
    vi.advanceTimersByTime(5000);
    close.blur();
    vi.advanceTimersByTime(1);
    hide(true);
    vi.advanceTimersByTime(5000);
    expect(shown()).toEqual(['A']);
    hide(false);
    vi.advanceTimersByTime(101);
    expect(shown()).toEqual([]);
  });

  it('shows a limited number and queues the rest in order', () => {
    toast.configure({ limit: 2 });
    const [a] = ['a', 'b', 'c', 'd'].map((title) => toast({ title, duration: 0 }));
    expect(shown()).toEqual(['a', 'b']);
    a.dismiss();
    expect(shown()).toEqual(['b', 'c']);
    toast.dismiss();
    expect(shown()).toEqual([]);
  });

  it('a queued toast can be changed or dismissed before it shows', () => {
    toast.configure({ limit: 1 });
    const a = toast({ title: 'a', duration: 0 });
    const b = toast({ title: 'b', duration: 0 });
    const c = toast({ title: 'c', duration: 0 });
    b.dismiss();
    c.update('c2');
    a.dismiss();
    expect(shown()).toEqual(['c2']);
  });

  it('promise() goes from loading to success or error', async () => {
    const ok = toast.promise(Promise.resolve(3), { loading: 'Saving', success: (n) => `Saved ${n}`, error: 'No' });
    expect(shown()).toEqual(['Saving']);
    expect(await ok).toBe(3);
    expect(shown()).toEqual(['Saved 3']);
    toast.dismiss();
    const bad = toast.promise(() => Promise.reject(new Error('offline')), { loading: 'Saving', success: 'Yes', error: (e) => ({ title: 'Failed', description: (e as Error).message }) });
    await expect(bad).rejects.toThrow('offline');
    expect(document.querySelector('.krate-toast')!.getAttribute('data-variant')).toBe('destructive');
    expect(document.querySelector('.krate-toast-description')!.textContent).toBe('offline');
  });

  it('announces in a status or alert region outside the toast', () => {
    toast({ title: 'Saved', description: 'All good', duration: 0 });
    toast({ title: 'Failed', variant: 'destructive', duration: 0 });
    vi.advanceTimersByTime(150);
    expect(document.querySelector('[role=status]')!.textContent).toBe('Saved. All good');
    expect(document.querySelector('[role=alert]')!.textContent).toBe('Failed');
    expect(document.querySelector('.krate-toast [role=status], .krate-toast[role=status]')).toBeNull();
  });

  it('moves the focus to the next toast, then back where it was', () => {
    document.body.insertAdjacentHTML('beforeend', '<button id="before">x</button>');
    const before = document.getElementById('before')!;
    before.focus();
    const a = toast({ title: 'a', duration: 0 });
    const b = toast({ title: 'b', duration: 0 });
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'F8', bubbles: true }));
    expect(document.activeElement).toBe(document.querySelector('.krate-toaster'));
    const close = (id: string) => document.getElementById(id)!.querySelector('button')!;
    close(a.id).dispatchEvent(new FocusEvent('focusin', { bubbles: true, relatedTarget: before }));
    close(a.id).focus();
    close(a.id).dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(document.activeElement).toBe(close(b.id));
    close(b.id).click();
    expect(document.activeElement).toBe(before);
    before.remove();
  });
});
