import { Component } from "react";

type Props = { start: number; label: string };

class Counter extends Component<Props, { count: number; history: number[] }> {
  constructor(props: Props) {
    super(props);
    this.state = { count: props.start * 2, history: [props.start] };
    this.increment = this.increment.bind(this);
  }

  increment() {
    this.setState({ count: this.state.count + 1 });
  }

  describe() {
    return `${this.props.label}: ${this.state.count}`;
  }

  render() {
    return (
      <section>
        <h2>{this.describe()}</h2>
        <button onClick={this.increment}>+1</button>
        <p>history {this.state.history.join(",")}</p>
      </section>
    );
  }
}

export default function Fixture() {
  return (
    <main>
      <Counter start={2} label="first" />
      <Counter start={5} label="second" />
    </main>
  );
}
