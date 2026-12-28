// Chromium in the shape of krate-headless ax.
const SKIP = new Set(['none', 'generic', 'InlineTextBox', 'LineBreak']);
const KEEP = ['focusable', 'focused', 'disabled', 'readonly', 'required', 'multiselectable', 'multiline', 'modal', 'busy', 'atomic', 'checked', 'pressed', 'expanded', 'selected', 'level', 'valuemin', 'valuemax', 'url', 'live', 'invalid', 'roledescription'];

export async function tree(client) {
  const { nodes } = await client.send('Accessibility.getFullAXTree');
  const byId = new Map(nodes.map((n) => [n.nodeId, n]));
  // A page that is only there to hold something has its content in its place.
  const told = (n) => {
    const children = (n.childIds ?? []).flatMap((id) => (byId.has(id) ? told(byId.get(id)) : []));
    const role = n.role?.value ?? '';
    const name = n.name?.value ?? '';
    const props = Object.fromEntries((n.properties ?? []).map((p) => [p.name, p.value.value]));
    const bare = SKIP.has(role) && !(role === 'generic' && (name || props.focusable));
    if (n.ignored || bare || role === '') return children;
    const node = { role, name };
    if (n.description?.value) node.description = n.description.value;
    if (n.value?.value !== undefined && n.value.value !== '') node.value = String(n.value.value);
    for (const key of KEEP) {
      const value = props[key];
      if (value === undefined || value === false || value === '') {
        if (!['checked', 'pressed', 'expanded', 'selected'].includes(key) || value === undefined) continue;
      }
      node[key] = String(value);
    }
    if (children.length) node.children = children;
    return [node];
  };
  return told(nodes.find((n) => !n.parentId))[0];
}
