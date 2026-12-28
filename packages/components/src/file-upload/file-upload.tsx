import './file-upload.css';
import '../visually-hidden/visually-hidden.css';
import { createSignal, onCleanup, onMount } from '@krate/runtime';
import type { NativeInputProps } from '../native';
import { addFiles, formatSize, type RejectedFile } from './file-rules';

export type { RejectedFile, RejectReason } from './file-rules';

export interface FileUploadTexts {
  /** In the drop area. */
  browse?: string;
  drop?: string;
  remove?: (name: string) => string;
  selected?: (count: number) => string;
  rejected?: (rejected: RejectedFile, rules: { maxSize?: number; maxFiles?: number }) => string;
}

/**
 * Every attribute and event of `<input type="file">` is accepted and put on the
 * input; `class` goes on the element around it.
 */
export interface FileUploadProps extends NativeInputProps {
  /** Accessible name of the input. Default "Upload files" or "Upload a file". */
  label?: string;
  /** Text under the first line of the drop area, for the limits. */
  description?: string;
  /** Largest size of one file in bytes. */
  maxSize?: number;
  /** Largest number of files, with `multiple`. */
  maxFiles?: number;
  /** Runs with every chosen file after each change. */
  onFilesChange?: (files: File[]) => void;
  /** Runs with the files that were left out and why. */
  onReject?: (rejected: RejectedFile[]) => void;
  /** Percent uploaded (a bar is shown), or anything else to show for the file. */
  progress?: (file: File) => any;
  texts?: FileUploadTexts;
}

function rejectText(r: RejectedFile, rules: { maxSize?: number; maxFiles?: number }): string {
  if (r.reason === 'type') return r.file.name + ' is not an accepted type of file.';
  if (r.reason === 'size') return r.file.name + ' is larger than ' + formatSize(rules.maxSize || 0) + '.';
  return r.file.name + ' was left out: no more than ' + rules.maxFiles + (rules.maxFiles === 1 ? ' file.' : ' files.');
}

/**
 * File input with a drop area, a list with previews, and checks of type, size and
 * number. The native input covers the drop area, so choosing, dropping and
 * posting the form work without JavaScript, and the input always holds
 * exactly the files on the list. Check files on the server as well.
 */
export function FileUpload(props: FileUploadProps) {
  const { label, description, maxSize, maxFiles, onFilesChange, onReject, progress, texts, onChange, class: cls, className, ...rest } = props;
  const many = !!props.multiple;
  const t = texts || {};
  const [files, setFiles] = createSignal<File[]>([]);
  const [status, setStatus] = createSignal('');
  const [problems, setProblems] = createSignal<string[]>([]);
  const [over, setOver] = createSignal(false);
  const previews = new Map<File, string>();
  let root: HTMLElement | null = null;

  const input = () => root && (root.querySelector('.krate-file-input') as HTMLInputElement | null);
  const count = (n: number) => (t.selected ? t.selected(n) : n === 1 ? '1 file selected' : n + ' files selected');

  function preview(file: File): string | undefined {
    if (!/^image\/(png|jpe?g|gif|webp|avif|svg\+xml|bmp)$/.test(file.type)) return undefined;
    let url = previews.get(file);
    if (!url) previews.set(file, (url = URL.createObjectURL(file)));
    return url;
  }

  function release(keep: File[]) {
    previews.forEach((url, file) => {
      if (keep.includes(file)) return;
      URL.revokeObjectURL(url);
      previews.delete(file);
    });
  }

  // The input's own list is what a form posts.
  function apply(next: File[]) {
    const el = input();
    if (el) {
      const data = new DataTransfer();
      next.forEach((f) => data.items.add(f));
      el.files = data.files;
    }
    setFiles(next);
    release(next);
    setStatus(count(next.length));
    if (onFilesChange) onFilesChange(next);
  }

  function handleChange(e: any) {
    const picked = Array.from((e.target as HTMLInputElement).files || []);
    // Closing the picker without a choice empties the input in some browsers.
    if (!picked.length) {
      apply(files());
    } else {
      const { files: next, rejected } = addFiles(many ? files() : [], many ? picked : picked.slice(0, 1), { accept: props.accept, maxSize, maxFiles: many ? maxFiles : 1 });
      setProblems(rejected.map((r) => (t.rejected ? t.rejected(r, { maxSize, maxFiles }) : rejectText(r, { maxSize, maxFiles }))));
      apply(next.length || many ? next : files());
      if (rejected.length && onReject) onReject(rejected);
    }
    if (onChange) onChange(e);
  }

  function remove(file: File) {
    const at = files().indexOf(file);
    setProblems([]);
    apply(files().filter((f) => f !== file));
    requestAnimationFrame(() => {
      const buttons = root ? (Array.from(root.querySelectorAll('.krate-file-remove')) as HTMLElement[]) : [];
      const next = buttons[Math.min(at, buttons.length - 1)] || input();
      if (next) next.focus();
    });
  }

  onMount(() => {
    const el = input();
    const form = el && el.form;
    const reset = () => {
      setFiles([]);
      setProblems([]);
      setStatus('');
      release([]);
    };
    if (form) form.addEventListener('reset', reset);
    onCleanup(() => {
      if (form) form.removeEventListener('reset', reset);
      release([]);
    });
  });

  return (
    <div class={"krate-file-upload" + (cls ? " " + cls : "") + (className ? " " + className : "")} ref={(el: Element) => { root = el as HTMLElement; }}>
      <div class="krate-file-drop" data-over={over() ? "true" : undefined} onDragEnter={() => setOver(true)} onDragLeave={() => setOver(false)} onDrop={() => setOver(false)}>
        <input aria-label={label || (many ? "Upload files" : "Upload a file")} {...rest} class="krate-file-input" type="file" onChange={handleChange} />
        <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 16V4M7 9l5-5 5 5M4 16v4h16v-4" />
        </svg>
        <span class="krate-file-text"><strong>{t.browse || (many ? "Choose files" : "Choose a file")}</strong> {t.drop || "or drop them here"}</span>
        {description ? <span class="krate-file-description">{description}</span> : null}
      </div>
      {files().length > 0 ? (
        <ul class="krate-file-list">
          {files().map((file) => (
            <li key={file.name + file.size + file.lastModified} class="krate-file-row">
              {preview(file) ? <img class="krate-file-preview" src={preview(file)} alt="" width="36" height="36" /> : <span class="krate-file-preview" aria-hidden="true">{(file.name.split('.').pop() || '').slice(0, 4)}</span>}
              <span class="krate-file-main">
                <span class="krate-file-name">{file.name}</span>
                <span class="krate-file-size">{formatSize(file.size)}</span>
                {progress ? <FileProgress name={file.name} value={progress(file)} /> : null}
              </span>
              <button class="krate-file-remove" type="button" aria-label={t.remove ? t.remove(file.name) : "Remove " + file.name} onClick={() => remove(file)}>×</button>
            </li>
          ))}
        </ul>
      ) : null}
      <div class="krate-file-problems" role="alert">{problems().map((p) => <p>{p}</p>)}</div>
      <span class="krate-visually-hidden" role="status">{status()}</span>
    </div>
  );
}

function FileProgress(props: { name: string; value: any }) {
  return typeof props.value === 'number' ? <progress class="krate-file-progress" max={100} value={props.value} aria-label={props.name} /> : <>{props.value}</>;
}
