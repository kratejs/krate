import { Component } from "react";

type Props = { userId: number; reset?: boolean };
type State = { userId: number; draft: string; seen: number };

class Editor extends Component<Props, State> {
  state: State = { userId: 0, draft: "keep", seen: 1 };

  static getDerivedStateFromProps(props: Props, state: State) {
    if (props.reset) {
      return null;
    }
    if (props.userId !== state.userId) {
      return { userId: props.userId, draft: "" };
    }
    return null;
  }

  render() {
    return (
      <div>
        <p>user {this.state.userId}</p>
        <p>draft [{this.state.draft}] seen {this.state.seen}</p>
      </div>
    );
  }
}

class NoState extends Component<{ n: number }, { double: number }> {
  static getDerivedStateFromProps(props: { n: number }, state: null) {
    return { double: props.n * 2, wasNull: state === null };
  }

  render() {
    return <i>{this.state.double}</i>;
  }
}

export default function Fixture() {
  return (
    <section>
      <Editor userId={7} />
      <Editor userId={0} reset />
      <NoState n={21} />
    </section>
  );
}
