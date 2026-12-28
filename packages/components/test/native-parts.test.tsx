import { describe, it, expect } from 'vitest';
import { Link } from '@krate/runtime';
import { Table } from '../src/table/table';
import { LinkButton } from '../src/link-button/link-button';
import { Avatar } from '../src/avatar/avatar';
import { toast } from '../src/toast/toast';
import { toast as fromApi } from '../src/toast/toast-api';

// The compiler provides <Link> as a global.
Object.assign(globalThis, { Link });

describe('table parts', () => {
  it('take the attributes of their element', () => {
    const head = Table.Head({ 'aria-sort': 'ascending', class: 'wide', style: 'width: 9rem', children: 'Name' }) as unknown as HTMLElement;
    expect(head.tagName).toBe('TH');
    expect(head.getAttribute('aria-sort')).toBe('ascending');
    expect(head.getAttribute('scope')).toBe('col');
    expect(head.className).toBe('krate-table-head wide');
    expect(head.style.width).toBe('9rem');
    const row = Table.Row({ className: 'on', 'data-id': '7', children: 'x' }) as unknown as HTMLElement;
    expect(row.className).toBe('krate-table-row on');
    expect(row.dataset.id).toBe('7');
    expect((Table.Head({ scope: 'row', children: 'x' }) as unknown as HTMLElement).getAttribute('scope')).toBe('row');
    const cell = Table.Cell({ colspan: 3, title: 'all', children: 'x' }) as unknown as HTMLElement;
    expect(cell.getAttribute('colspan')).toBe('3');
    expect(cell.title).toBe('all');
  });
});

describe('LinkButton', () => {
  it('is a link of the router, with an outline variant', () => {
    const a = LinkButton({ href: '/a', variant: 'outline', target: '_blank', rel: 'noopener', children: 'Go' }) as unknown as HTMLElement;
    expect(a.tagName).toBe('A');
    expect(a.className).toContain('krate-link-button-outline');
    expect(a.getAttribute('target')).toBe('_blank');
    expect(a.getAttribute('rel')).toBe('noopener');
  });
});

describe('Avatar', () => {
  it('shows the fallback without an image', () => {
    const initials = Avatar({ fallback: 'AB' }) as unknown as HTMLElement;
    expect(initials.querySelector('img')).toBeNull();
    expect(initials.textContent).toBe('AB');
    const image = Avatar({ src: '/no.png', alt: 'Ann', fallback: 'AN' }) as unknown as HTMLElement;
    const img = image.querySelector('img')!;
    expect(img.getAttribute('alt')).toBe('Ann');
  });
});

describe('toast', () => {
  it('comes from its component module too', () => {
    expect(toast).toBe(fromApi);
  });
});
