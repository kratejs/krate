import { Component, lazy, Suspense } from 'react';
let reject;
const Broken = lazy(() => new Promise((_, fail) => { reject = fail; }));
class Boundary extends Component {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  render() { return this.state.failed ? <p>caught</p> : this.props.children; }
}
export default function Page() {
  return <div><button id="fail" onClick={() => reject(new Error('broken'))}>fail</button>
    <Boundary><Suspense fallback={<p>waiting</p>}><Broken /></Suspense></Boundary></div>;
}
