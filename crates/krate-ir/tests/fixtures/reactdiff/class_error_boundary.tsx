import { Component } from "react";

class Boundary extends Component<{ children?: any; name: string }, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch() {
    throw new Error("never runs on the server");
  }

  componentDidMount() {
    throw new Error("never runs on the server");
  }

  render() {
    if (this.state.error) {
      return <p className="fallback">failed</p>;
    }
    return (
      <div data-boundary={this.props.name}>
        {this.props.children}
      </div>
    );
  }
}

function Profile(props: { name: string }) {
  return <p>{props.name}</p>;
}

export default function Fixture() {
  return (
    <Boundary name="outer">
      <Profile name="Ada" />
      <Boundary name="inner">
        <Profile name="Grace" />
      </Boundary>
    </Boundary>
  );
}
