// Mounting real React islands ("krate:island-react"), shared by the React
// island entries of every page. They are client-rendered: the host holds
// the fallback until React mounts.

import { Component, createElement } from 'react';
import { createRoot } from 'react-dom/client';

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

export function mountWith(Island, host, props) {
  host.textContent = '';
  const root = createRoot(host);
  const tree = (p) => createElement(Boundary, { host }, createElement(Island, p));
  root.render(tree(props));
  return {
    update(p) {
      root.render(tree(p));
    },
    unmount() {
      root.unmount();
    },
  };
}
