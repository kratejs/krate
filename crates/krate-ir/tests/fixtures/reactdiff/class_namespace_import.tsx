import * as React from "react";

class Title extends React.Component<{ text: string }> {
  render() {
    return <h1>{this.props.text}</h1>;
  }
}

class Sub extends React.PureComponent<{ text: string }> {
  render() {
    return <h2>{this.props.text}</h2>;
  }
}

export default function Fixture() {
  return (
    <header>
      <Title text="Hello" />
      <Sub text="world" />
    </header>
  );
}
