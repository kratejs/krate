// Mounting Preact islands ("krate:island-preact"), shared by the Preact
// island entries of every page.

import { Component, h, hydrate, render } from 'preact';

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

/** Mounts an island component into its host, hydrating server content. */
export function mountWith(Island, host, props) {
  const tree = (p) => h(Boundary, { host }, h(Island, p));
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
