// The React tree of a real React island ("krate:island-react-tree"). The
// browser mount and the build's server render both use it, so hydration
// sees the tree the server rendered (the same components, so the same
// useId positions).

import { Component, createElement } from 'react';

class Boundary extends Component {
  constructor(props) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(error) {
    return { error };
  }
  componentDidCatch(error) {
    this.props.host?.setAttribute('data-krate-island-error', '');
    console.error(error);
  }
  render() {
    return this.state.error ? null : this.props.children;
  }
}

/** The island component with its props, in the island's error boundary. */
export function islandTree(Island, props, host) {
  return createElement(Boundary, { host }, createElement(Island, props));
}
