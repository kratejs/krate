// The client side of a runtime component (see runtime_module_stub).
/**
 * A runtime component: the server renders it per request between
 * `<!--krate:h:ID-->` markers, and the client keeps that markup as it is.
 */
function __krateHole() {
  return {
    __ka: 1,
    mount() {
      return document.createComment('krate:h');
    },
    adopt(c) {
      // The portable server keeps its region markers around the hole.
      const region = (x) => x && x.nodeType === 8 && /^\/?(region|suspense):/.test(x.data);
      let n = c.next;
      while (region(n)) n = n.nextSibling;
      if (!n || n.nodeType !== 8 || !n.data.startsWith('krate:h:')) return;
      const end = '/' + n.data;
      let m = n.nextSibling;
      while (m && !(m.nodeType === 8 && m.data === end)) m = m.nextSibling;
      m = m ? m.nextSibling : null;
      while (region(m)) m = m.nextSibling;
      c.next = m;
    },
  };
}
