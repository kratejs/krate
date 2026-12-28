import { Component } from "react";

export default class Boundary extends Component<{ children?: any; name: string }, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  componentDidCatch(e: Error) {
    console.log("caught", e.message, this.props.name);
  }
  reset = () => this.setState({ error: null });
  render() {
    if (this.state.error) return <button onClick={this.reset}>retry {this.props.name}</button>;
    return this.props.children;
  }
}
