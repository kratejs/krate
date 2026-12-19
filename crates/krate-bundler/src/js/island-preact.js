// Mounting Preact islands ("krate:island-preact"), shared by the Preact
// island entries of every page.

import { Component, h, hydrate, render } from 'preact';
import 'krate:preact-action-forms';

class Boundary extends Component {
  constructor(props) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(error) {
    return { error };
  }
  componentDidCatch(error) {
    this.props.host.setAttribute('data-krate-island-error', '');
    console.error(error);
  }
  render() {
    return this.state.error ? null : this.props.children;
  }
}

/**
 * Mounts an island component into its host, hydrating server content.
 *
 * Preact numbers useId() from P0-0 in every root, so islands would repeat
 * each other's ids. The root takes the mask its server render used (the
 * island id and the use's ordinal, data-id-prefix when not the first use),
 * shared by every render into the host so the counter continues.
 */
export function mountWith(Island, host, props) {
  const mask = (host.__krateMask ||= [
    host.getAttribute('data-id-prefix') || host.getAttribute('data-island') + '-0',
    0,
  ]);
  const tree = (p) => {
    const root = h(Boundary, { host }, h(Island, p));
    root.__m = mask;
    return root;
  };
  if (host.hasAttribute('data-ssr')) hydrate(tree(props), host);
  else {
    host.textContent = '';
    render(tree(props), host);
  }
  return {
    update(p) {
      render(tree(p), host);
    },
    unmount() {
      render(null, host);
    },
  };
}
