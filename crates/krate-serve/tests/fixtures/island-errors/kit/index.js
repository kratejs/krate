import { Component, createElement as h, useEffect, useState } from 'react';

export function Update({ id }) {
  const [n, set] = useState(0);
  if (n) throw new Error(id + ' failed');
  return h('button', { id, onClick: () => set(1) }, id);
}

export function Effect({ id }) {
  const [on, set] = useState(false);
  useEffect(() => {
    if (on) throw new Error(id + ' failed');
  }, [on]);
  return h('button', { id, onClick: () => set(true) }, id);
}

// The server renders it, the browser cannot.
export function Start({ id }) {
  if (typeof window !== 'undefined') throw new Error(id + ' failed');
  return h('b', { id }, h('i', null, 'from the server'), ' and more');
}

export function Label({ id, text }) {
  return h('em', { id }, text);
}

class Own extends Component {
  constructor(props) {
    super(props);
    this.state = { failed: false };
  }
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? h('u', null, 'own boundary') : this.props.children;
  }
}

export function Safe({ id }) {
  return h(Own, null, h(Update, { id }));
}
