import { Component } from "react";

class Toggle extends Component<{ on: boolean; name: string }> {
  state = { on: this.props.on, clicks: 0 };
  prefix = "toggle-" + this.props.name;
  static count = 3;

  handleClick = () => {
    this.setState({ on: !this.state.on, clicks: this.state.clicks + 1 });
  };

  label = () => (this.state.on ? "on" : "off");

  render() {
    return (
      <button id={this.prefix} onClick={this.handleClick} aria-pressed={this.state.on}>
        {this.label()} ({Toggle.count})
      </button>
    );
  }
}

export default function Fixture() {
  return (
    <div>
      <Toggle on name="a" />
      <Toggle on={false} name="b" />
    </div>
  );
}
