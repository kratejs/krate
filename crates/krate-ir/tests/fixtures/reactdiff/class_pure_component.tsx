import { Component, PureComponent } from "react";

class Row extends PureComponent<{ label: string; value: number }> {
  render() {
    const pure = (this as any).isPureReactComponent === true;
    return (
      <li>
        {this.props.label}={this.props.value} {pure ? "pure" : "plain"} {this instanceof Component ? "component" : "other"}
      </li>
    );
  }
}

export default function Fixture() {
  const rows = [
    { label: "a", value: 1 },
    { label: "b", value: 2 },
  ];
  return (
    <ul>
      {rows.map((r) => (
        <Row key={r.label} label={r.label} value={r.value} />
      ))}
    </ul>
  );
}
