// Mounting real React islands ("krate:island-react"), shared by the React
// island entries of every page. A host the build rendered (data-ssr) is
// hydrated: React adopts the server markup. Any other host holds its
// fallback until React mounts and replaces it.
//
// data-id-prefix is the identifierPrefix the server rendered the island
// with: useId gives the same ids on both sides, and the roots of a page
// never share ids.

import { createRoot, hydrateRoot } from 'react-dom/client';
import { islandTree } from 'krate:island-react-tree';

export function mountWith(Island, host, props) {
  const tree = (p) => islandTree(Island, p, host);
  const options = {};
  const prefix = host.getAttribute('data-id-prefix');
  if (prefix) options.identifierPrefix = prefix;
  let root;
  if (host.hasAttribute('data-ssr')) root = hydrateRoot(host, tree(props), options);
  else {
    host.textContent = '';
    root = createRoot(host, options);
    root.render(tree(props));
  }
  return {
    update(p) {
      root.render(tree(p));
    },
    unmount() {
      root.unmount();
    },
  };
}
