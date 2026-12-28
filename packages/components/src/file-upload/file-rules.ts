export interface FileRules {
  /** Like the input's `accept`: ".pdf", "image/*", "text/plain", comma separated. */
  accept?: string;
  /** Largest size of one file in bytes. */
  maxSize?: number;
  maxFiles?: number;
}

export type RejectReason = 'type' | 'size' | 'count';

export interface RejectedFile {
  file: File;
  reason: RejectReason;
}

/** Whether a file matches an `accept` list, by name ending or media type. */
export function accepts(file: { name: string; type: string }, accept?: string): boolean {
  const rules = (accept || '').split(',').map((r) => r.trim().toLowerCase()).filter(Boolean);
  if (!rules.length) return true;
  const name = file.name.toLowerCase();
  const type = file.type.toLowerCase();
  return rules.some((rule) => {
    if (rule[0] === '.') return name.endsWith(rule);
    if (rule === '*/*') return true;
    return rule.endsWith('/*') ? type.startsWith(rule.slice(0, -1)) : type === rule;
  });
}

export function sameFile(a: File, b: File): boolean {
  return a.name === b.name && a.size === b.size && a.lastModified === b.lastModified;
}

/** Adds files to the ones already chosen and sorts out those that break a rule. */
export function addFiles(chosen: File[], added: File[], rules: FileRules): { files: File[]; rejected: RejectedFile[] } {
  const files = chosen.slice();
  const rejected: RejectedFile[] = [];
  for (const file of added) {
    if (files.some((f) => sameFile(f, file))) continue;
    if (!accepts(file, rules.accept)) rejected.push({ file, reason: 'type' });
    else if (rules.maxSize && file.size > rules.maxSize) rejected.push({ file, reason: 'size' });
    else if (rules.maxFiles && files.length >= rules.maxFiles) rejected.push({ file, reason: 'count' });
    else files.push(file);
  }
  return { files, rejected };
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return bytes + ' B';
  const units = ['KB', 'MB', 'GB', 'TB'];
  let n = bytes / 1024;
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return (n < 10 ? Math.round(n * 10) / 10 : Math.round(n)) + ' ' + units[i];
}
