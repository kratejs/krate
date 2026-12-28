import { afterEach, expect, test, vi } from 'vitest';
import { registerLayer } from '../src/dismissable-layer/dismissable-layer';

const cleanups: Array<() => void> = [];
afterEach(() => {
  cleanups.splice(0).forEach((fn) => fn());
  document.body.replaceChildren();
});

function escape() {
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
}

test('dismisses the deepest layer once even when children mount first', () => {
  const parent = document.createElement('div');
  const child = document.createElement('div');
  parent.append(child);
  document.body.append(parent);
  const outer = vi.fn();
  const inner = vi.fn();
  const remove = registerLayer(child, { onDismiss: () => { inner(); remove(); } });
  cleanups.push(remove, registerLayer(parent, { onDismiss: outer }));
  escape();
  expect(inner).toHaveBeenCalledOnce();
  expect(outer).not.toHaveBeenCalled();
  escape();
  expect(outer).toHaveBeenCalledOnce();
});

test('respects cancelled events, inside clicks, native dialogs and cleanup', () => {
  const layer = document.createElement('div');
  const dialog = document.createElement('dialog');
  dialog.open = true;
  document.body.append(layer, dialog);
  const dismiss = vi.fn();
  const remove = registerLayer(layer, {
    onDismiss: dismiss,
    onPointerDownOutside: (e) => e.preventDefault(),
  });
  cleanups.push(remove);
  layer.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
  document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true }));
  dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  expect(dismiss).not.toHaveBeenCalled();
  document.body.dispatchEvent(new FocusEvent('focusin', { bubbles: true }));
  expect(dismiss).toHaveBeenCalledOnce();
  remove();
  escape();
  expect(dismiss).toHaveBeenCalledOnce();
});
