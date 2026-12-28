import { describe, expect, it } from 'vitest';
import { Command } from '../src/command/command';
import { CommandDialog } from '../src/command/command-dialog';

const items = [
  { value: 'home', label: 'Home', group: 'Pages', href: '/' },
  { value: 'theme', label: 'Theme', group: 'Actions' },
  { value: 'orders', label: 'Orders', group: 'Pages' },
];

describe('Command', () => {
  it('groups items and numbers them in the order on screen', () => {
    const el = Command({ items, grouped: true, id: 'c' }) as unknown as HTMLElement;
    const groups = Array.from(el.querySelectorAll('[role=group]'), (g) => [g.getAttribute('aria-label'), ...Array.from(g.querySelectorAll('[role=option]'), (o) => o.id + ' ' + o.textContent)]);
    expect(groups).toEqual([['Pages', 'c-opt-0 Home', 'c-opt-1 Orders'], ['Actions', 'c-opt-2 Theme']]);
    expect(el.querySelector('[role=option] a')).toBeNull();
    expect(el.querySelector('a[role=option]')!.getAttribute('tabindex')).toBe('-1');
  });
});

describe('CommandDialog', () => {
  it('is a named dialog, closed at first, with a button that says its shortcut', () => {
    const root = document.createElement('div');
    root.append(CommandDialog({ items, children: 'Search' }) as unknown as Node);
    const dialog = root.querySelector('dialog')!;
    expect([dialog.getAttribute('aria-label'), dialog.open, dialog.querySelector('input')]).toEqual(['Command palette', false, null]);
    const button = root.querySelector('button')!;
    expect([button.getAttribute('aria-haspopup'), button.getAttribute('aria-keyshortcuts')]).toEqual(['dialog', 'Control+K Meta+K']);
  });
});
