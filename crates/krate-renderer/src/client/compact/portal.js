import { insertAt, own, place, removeRest, skip } from 'krate:compact';
import { krateEventRoot } from 'krate:dist/events.js';

/** createPortal: what the server wrote for it is in a template here. */
export const portal = (build, target) => ({
  place(c) {
    skip(c);
    const t = c.next;
    const anchor = document.createComment('');
    const sent = t && t !== c.end && t.localName === 'template' && t.hasAttribute('data-krate-portal');
    if (sent) {
      c.next = t.nextSibling;
      t.replaceWith(anchor);
    } else insertAt(c, anchor);
    const into = target();
    if (!into || !into.nodeType) return;
    const s = document.createComment('');
    const e = document.createComment('');
    into.append(s);
    if (sent) into.append(t.content);
    into.append(e);
    const page = document.getElementById('root');
    if (into.nodeType === 1 && !(page && page.contains(into))) krateEventRoot(into);
    const at = { parent: into, next: s.nextSibling, end: e };
    place(build(), at);
    removeRest(at, e);
    // Events go on from where the portal is.
    for (let n = s.nextSibling; n !== e; n = n.nextSibling) n.__kpp = n.__cpp = anchor;
    own(() => {
      while (s.nextSibling && s.nextSibling !== e) s.nextSibling.remove();
      s.remove();
      e.remove();
    });
  },
});
