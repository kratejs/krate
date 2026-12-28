import { afterEach, describe, expect, it, test, vi } from 'vitest';
import { CopyButton } from '../src/copy-button/copy-button';
import { copyText } from '../src/copy-button/copy-text';

afterEach(() => {
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, 'execCommand');
});

describe('copyText', () => {
  it('uses the clipboard API', async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal('navigator', { clipboard: { writeText } });
    expect(await copyText('a')).toBe(true);
    expect(writeText).toHaveBeenCalledWith('a');
  });

  it('falls back without the API and reports a failure', async () => {
    vi.stubGlobal('navigator', {});
    let copied = '';
    Object.assign(document, {
      execCommand: () => {
        copied = document.querySelector('textarea')!.value;
        return true;
      },
    });
    expect(await copyText('b')).toBe(true);
    expect(copied).toBe('b');
    expect(document.querySelector('textarea')).toBeNull();
    Object.assign(document, { execCommand: () => false });
    expect(await copyText('c')).toBe(false);
  });
});

test('the status that says "Copied" is beside the button, where screen readers hear it', () => {
  const root = document.createElement('div');
  root.append(CopyButton({ value: 'x', iconOnly: true }) as unknown as Node);
  const button = root.querySelector('button')!;
  const status = root.querySelector('[role=status]')!;
  expect(button.contains(status)).toBe(false);
  expect(button.getAttribute('aria-label')).toBe('Copy');
});
