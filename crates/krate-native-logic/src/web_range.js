// The engine's ranges move with the document, which needs operations the
// compiled pages' host does not have. This is its earlier, still range: a
// start and an end in one parent.
class Range {
  constructor() {
    this.startContainer = documentTarget;
    this.startOffset = 0;
    this.endContainer = documentTarget;
    this.endOffset = 0;
  }
  get collapsed() {
    return this.startContainer === this.endContainer && this.startOffset === this.endOffset;
  }
  get commonAncestorContainer() {
    let a = this.startContainer;
    while (a !== null && !a.contains(this.endContainer)) a = a.parentNode;
    return a;
  }
  setStart(node, offset) {
    this.startContainer = node;
    this.startOffset = offset;
  }
  setEnd(node, offset) {
    this.endContainer = node;
    this.endOffset = offset;
  }
  static _index(node) {
    let i = 0;
    for (let p = node.previousSibling; p !== null; p = p.previousSibling) i++;
    return i;
  }
  setStartBefore(node) {
    this.setStart(node.parentNode, Range._index(node));
  }
  setStartAfter(node) {
    this.setStart(node.parentNode, Range._index(node) + 1);
  }
  setEndBefore(node) {
    this.setEnd(node.parentNode, Range._index(node));
  }
  setEndAfter(node) {
    this.setEnd(node.parentNode, Range._index(node) + 1);
  }
  selectNode(node) {
    this.setStartBefore(node);
    this.setEndAfter(node);
  }
  selectNodeContents(node) {
    this.setStart(node, 0);
    this.setEnd(node, node.nodeType === 3 || node.nodeType === 8 ? node.length : node.childNodes.length);
  }
  collapse(toStart) {
    if (toStart) this.setEnd(this.startContainer, this.startOffset);
    else this.setStart(this.endContainer, this.endOffset);
  }
  _nodes() {
    if (this.startContainer !== this.endContainer) throw domError('NotSupportedError', 'Ranges across containers are not supported.');
    if (this.startContainer.nodeType !== 1 && this.startContainer.nodeType !== 11 && this.startContainer.nodeType !== 9) return [];
    return [...this.startContainer.childNodes].slice(this.startOffset, this.endOffset);
  }
  deleteContents() {
    for (const node of this._nodes()) removeNode(node);
    this.endOffset = this.startOffset;
  }
  extractContents() {
    const frag = documentTarget.createDocumentFragment();
    for (const node of this._nodes()) frag.appendChild(node);
    this.endOffset = this.startOffset;
    return frag;
  }
  cloneContents() {
    const frag = documentTarget.createDocumentFragment();
    for (const node of this._nodes()) frag.appendChild(node.cloneNode(true));
    return frag;
  }
  insertNode(node) {
    const c = this.startContainer;
    insertNode(c, node, c.childNodes[this.startOffset] || null);
  }
  createContextualFragment(html) {
    const c = this.startContainer;
    const el = c.nodeType === 1 ? c : c.parentElement;
    return wrap(n.parse(el !== null ? el[kId] : -1, String(html)));
  }
  getBoundingClientRect() {
    const c = this.startContainer.nodeType === 1 ? this.startContainer : this.startContainer.parentElement;
    return c ? c.getBoundingClientRect() : new DOMRect();
  }
  getClientRects() {
    return [this.getBoundingClientRect()];
  }
  cloneRange() {
    const r = new Range();
    r.setStart(this.startContainer, this.startOffset);
    r.setEnd(this.endContainer, this.endOffset);
    return r;
  }
  detach() {}
  toString() {
    if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) return this.startContainer.data.slice(this.startOffset, this.endOffset);
    return this._nodes()
      .map((x) => x.textContent)
      .join('');
  }
}

