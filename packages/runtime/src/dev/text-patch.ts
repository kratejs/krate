type Edit = {
  path: number[];
  tag: string;
  key: string;
  before: string;
  after: string;
  oldWrap: string;
  newWrap: string;
};

const wrappers = new Set(['strong', 'em', 'b', 'i', 'small', 'mark', '']);

// Validate the entire batch before touching the live tree. Avoid HTML parsing
// and retain the original text node, including when adding inline emphasis.
export function patchLabels(edits: Edit[]): boolean {
  const roots = document.querySelectorAll('#root');
  if (roots.length !== 1 || !Array.isArray(edits) || !edits.length) return false;
  const updates = new Map<Text, () => void>();
  for (const edit of edits) {
    if (!Array.isArray(edit.path) || !wrappers.has(edit.oldWrap) || !wrappers.has(edit.newWrap)) return false;
    let target: Node | undefined = roots[0];
    for (const i of edit.path) target = target?.childNodes[i];
    if (!(target instanceof HTMLElement) || target.localName !== edit.tag || target.childNodes.length !== 1 ||
      target.closest('[contenteditable]') || (target.getAttribute('data-k') ?? '') !== edit.key) return false;
    const parent = target;
    const leaf = edit.oldWrap ? parent.firstElementChild : parent;
    if (!leaf || leaf.childNodes.length !== 1 ||
      (edit.oldWrap && (leaf.localName !== edit.oldWrap || leaf.attributes.length))) return false;
    const text = leaf.firstChild;
    if (!(text instanceof Text) || text.data !== edit.before || updates.has(text)) return false;
    updates.set(text, () => {
      text.data = edit.after;
      if (edit.oldWrap !== edit.newWrap) {
        if (edit.newWrap) {
          const wrap = document.createElement(edit.newWrap);
          wrap.append(text);
          parent.replaceChildren(wrap);
        } else parent.replaceChildren(text);
      }
    });
  }
  for (const apply of updates.values()) apply();
  return true;
}
