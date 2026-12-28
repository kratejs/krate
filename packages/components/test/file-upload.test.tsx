import { describe, expect, it } from 'vitest';
import { accepts, addFiles, formatSize } from '../src/file-upload/file-rules';
import { FileUpload } from '../src/file-upload/file-upload';

const file = (name: string, size = 10, type = '') => new File(['x'.repeat(size)], name, { type, lastModified: 1 });

describe('FileUpload', () => {
  it('matches accept by ending, media type and wildcard', () => {
    const png = file('a.PNG', 1, 'image/png');
    expect(accepts(png, 'image/*')).toBe(true);
    expect(accepts(png, '.jpg, .png')).toBe(true);
    expect(accepts(png, 'image/jpeg,application/pdf')).toBe(false);
    expect(accepts(file('a.xyz'), 'image/*')).toBe(false);
    expect(accepts(file('a.xyz'))).toBe(true);
  });

  it('keeps the chosen files, skips repeats and says why a file is left out', () => {
    const a = file('a.txt');
    const { files, rejected } = addFiles([a], [file('a.txt'), file('big.txt', 99), file('c.exe'), file('b.txt'), file('d.txt')], { accept: '.txt', maxSize: 50, maxFiles: 2 });
    expect(files.map((f) => f.name)).toEqual(['a.txt', 'b.txt']);
    expect(rejected.map((r) => [r.file.name, r.reason])).toEqual([['big.txt', 'size'], ['c.exe', 'type'], ['d.txt', 'count']]);
  });

  it('formats sizes', () => {
    expect([0, 1023, 1536, 5 * 1024 * 1024, 3e12].map(formatSize)).toEqual(['0 B', '1023 B', '1.5 KB', '5 MB', '2.7 TB']);
  });

  it('is a native file input with a name', () => {
    const input = (FileUpload({ name: 'docs', multiple: true, accept: '.pdf', required: true }) as unknown as HTMLElement).querySelector('input')!;
    expect([input.type, input.name, input.multiple, input.accept, input.required, input.getAttribute('aria-label')]).toEqual(['file', 'docs', true, '.pdf', true, 'Upload files']);
  });
});
