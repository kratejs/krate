import { describe, expect, it, vi } from 'vitest';
import { Checkbox, Dialog, DialogTrigger, Slot, Switch, Toolbar, placeOverlay } from '../src';

describe('composition', () => {
  it('exports the same parts directly and through the root', () => {
    expect(Dialog.Root).toBe(Dialog);
    expect(Dialog.Trigger).toBe(DialogTrigger);
    expect(Toolbar.Root).toBe(Toolbar);
  });

  it('forwards a slot ref and honours cancellation by a child', () => {
    const child = document.createElement('button');
    child.addEventListener('click', e => e.preventDefault());
    const ref = { current: null };
    const handler = vi.fn();
    Slot({ ref, children: child, onClick: handler });
    expect(ref.current).toBe(child);
    child.click();
    expect(handler).not.toHaveBeenCalled();
  });

  it.each([Checkbox, Switch])('reports a checked change but keeps the controlled value', Component => {
    const changed = vi.fn();
    const label = Component({ checked: false, onCheckedChange: changed, children: 'Sync' }) as unknown as HTMLElement;
    const input = label.querySelector('input')!;
    document.body.append(label);
    try {
      input.click();
      expect(changed).toHaveBeenCalledWith(true);
      expect(input.checked).toBe(false);
    } finally { label.remove(); }
  });
});

describe('overlay collision handling', () => {
  const viewport = { width: 360, height: 640 };
  const popup = { width: 140, height: 90 };
  it('flips above the anchor and stays inside the right edge', () => {
    expect(placeOverlay({ left: 290, right: 350, top: 600, bottom: 620 }, popup, viewport))
      .toEqual({ x: 212, y: 506, side: 'top' });
  });
  it('aligns the inline start edge in RTL', () => {
    expect(placeOverlay({ left: 150, right: 220, top: 60, bottom: 100 }, popup, viewport, true))
      .toEqual({ x: 80, y: 104, side: 'bottom' });
  });
});
