import { Component } from "react";

class Legacy extends Component<{ base: number }, { n: number; log: string }> {
  state = { n: this.props.base, log: "init" };

  UNSAFE_componentWillMount() {
    this.setState({ n: this.state.n + 1, log: this.state.log + ",object" });
    this.setState((prev) => ({ n: prev.n * 10, log: prev.log + ",updater" }));
    this.setState(null);
  }

  render() {
    this.setState({ n: -1 });
    return (
      <p>
        {this.state.n} {this.state.log}
      </p>
    );
  }
}

class Assigns extends Component<{}, { v: string }> {
  componentWillMount() {
    this.state = { v: "assigned" };
  }

  render() {
    return <p>{this.state.v}</p>;
  }
}

export default function Fixture() {
  return (
    <div>
      <Legacy base={2} />
      <Assigns />
    </div>
  );
}
