import { Component } from "react";

export class Around extends Component<any, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? <p id="around">around</p> : this.props.children;
  }
}
