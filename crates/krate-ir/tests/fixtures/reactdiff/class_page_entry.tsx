import { Component } from "react";

function Item(props: { n: number }) {
  return <li>item {props.n}</li>;
}

export default class Fixture extends Component<{}, { items: number[] }> {
  state = { items: [1, 2, 3] };

  render() {
    return (
      <ol>
        {this.state.items.map((n) => (
          <Item key={n} n={n} />
        ))}
      </ol>
    );
  }
}
