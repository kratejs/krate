import { Component, useState } from "react";

function Badge(props: { text: string }) {
  const [n] = useState(3);
  return (
    <b>
      {props.text}x{n}
    </b>
  );
}

class Panel extends Component<{ title: string; children?: any }> {
  render() {
    return (
      <section>
        <h3>{this.props.title}</h3>
        <Badge text={this.props.title.toUpperCase()} />
        {this.props.children}
      </section>
    );
  }
}

class Outer extends Component<{ items: string[] }> {
  render() {
    return (
      <Panel title="outer">
        {this.props.items.map((item) => (
          <Panel key={item} title={item}>
            <Leaf value={item} />
          </Panel>
        ))}
      </Panel>
    );
  }
}

function Leaf(props: { value: string }) {
  return <em>leaf {props.value}</em>;
}

function Wrapper(props: { children?: any }) {
  return <div className="wrapper">{props.children}</div>;
}

export default function Fixture() {
  return (
    <Wrapper>
      <Outer items={["a", "b"]} />
      <Panel title="solo" />
    </Wrapper>
  );
}
