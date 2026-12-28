import { Component } from "react";

type Props = { label?: string | null; tone?: string; count: number };

class Pill extends Component<Props> {
  static defaultProps = { label: "item", tone: "neutral" };

  render() {
    return (
      <span className={"pill " + this.props.tone}>
        {this.props.count} {String(this.props.label)}
      </span>
    );
  }
}

export default function Fixture() {
  return (
    <p>
      <Pill count={1} />
      <Pill count={2} label="messages" tone={undefined} />
      <Pill count={3} label={null} tone="warning" />
    </p>
  );
}
