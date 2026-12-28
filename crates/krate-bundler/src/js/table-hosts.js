// Island hosts in tables ("krate:table-hosts"). An HTML parser moves an
// element a table cannot hold out of it, so the server writes the hosts and
// slots there as comments (tableHosts in @krate/runtime/server, table_hosts.rs
// at build time): <!--krate-host krate-island data-island="..."--> up to
// <!--/krate-host-->. This makes them elements again, before anything mounts.

const PARENTS = 'table,thead,tbody,tfoot,tr,colgroup';
const OPEN = 'krate-host ';

export function restoreHosts(root) {
  // What an island did not render waits in a template.
  for (const t of root.querySelectorAll('template[data-krate-slot]')) restoreHosts(t.content);
  for (const parent of [root, ...root.querySelectorAll(PARENTS)]) {
    const open = [];
    for (let n = parent.firstChild, next; n; n = next) {
      next = n.nextSibling;
      const host = open[open.length - 1];
      if (n.nodeType === 8 && n.data.startsWith(OPEN)) {
        const t = document.createElement('template');
        t.innerHTML = `<${n.data.slice(OPEN.length)}>`;
        const made = (parent.ownerDocument || document).importNode(t.content.firstChild, true);
        n.replaceWith(made);
        if (host) host.append(made);
        open.push(made);
      } else if (host && n.nodeType === 8 && n.data === '/krate-host') {
        open.pop();
        n.remove();
      } else if (host) host.append(n);
    }
  }
}
