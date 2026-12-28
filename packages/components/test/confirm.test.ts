import { beforeEach, describe, expect, it } from 'vitest';
import { confirm } from '../src/alert-dialog/confirm';

const dialog = () => document.querySelector('dialog') as HTMLDialogElement;
const press = (label: string) => Array.from(dialog().querySelectorAll('button')).find((b) => b.textContent === label)!.click();

describe('confirm()', () => {
  beforeEach(() => {
    document.body.innerHTML = '<button id="opener">Delete</button>';
    document.getElementById('opener')!.focus();
  });

  it('is a named alert dialog and resolves to the answer', async () => {
    const yes = confirm({ title: 'Delete?', description: 'For good.', confirmLabel: 'Delete', cancelLabel: 'Keep' });
    const d = dialog();
    expect(d.getAttribute('role')).toBe('alertdialog');
    expect(document.getElementById(d.getAttribute('aria-labelledby')!)!.textContent).toBe('Delete?');
    expect(document.getElementById(d.getAttribute('aria-describedby')!)!.textContent).toBe('For good.');
    press('Delete');
    expect(await yes).toBe(true);
    const no = confirm('Sure?');
    press('Cancel');
    expect(await no).toBe(false);
  });

  it('removes itself and gives the focus back', async () => {
    const answer = confirm('Delete?');
    expect(document.activeElement!.textContent).toBe('Confirm');
    dialog().close();
    expect(await answer).toBe(false);
    expect(dialog()).toBeNull();
    expect(document.activeElement!.id).toBe('opener');
    expect(document.documentElement.style.overflow).toBe('');
  });

  it('starts on Cancel when it is destructive and shows text as text', async () => {
    const answer = confirm({ title: '<b>x</b>', destructive: true });
    expect(document.activeElement!.textContent).toBe('Cancel');
    expect(dialog().querySelector('h2')!.textContent).toBe('<b>x</b>');
    press('Cancel');
    await answer;
  });
});
