import { describe, expect, it } from 'vitest';
import { Sidebar, SidebarGroup, SidebarItem } from '../src/sidebar/sidebar';

describe('Sidebar', () => {
  it('is a popover, so the drawer opens without JavaScript', () => {
    const el = Sidebar({ children: 'x' }) as unknown as HTMLElement;
    expect(el.getAttribute('popover')).toBe('auto');
    expect(el.id).toBe('krate-sidebar');
  });

  it('names a group by its label and renders a button without href', () => {
    const el = SidebarGroup({ label: 'Shop', children: SidebarItem({ children: 'Sign out' }) }) as unknown as HTMLElement;
    const list = el.querySelector('ul')!;
    expect(el.querySelector('#' + list.getAttribute('aria-labelledby'))!.textContent).toBe('Shop');
    expect(el.querySelector('li > button')!.getAttribute('title')).toBe('Sign out');
  });
});
