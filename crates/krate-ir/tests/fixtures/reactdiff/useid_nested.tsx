import { Component, Fragment, useId } from "react";

function Leaf(props: { tag: string }) {
  const id = useId();
  return <i data-tag={props.tag} id={id} />;
}

function Group(props: { children?: any; name: string }) {
  const id = useId();
  return (
    <fieldset id={id}>
      <legend>{props.name}</legend>
      {props.children}
    </fieldset>
  );
}

function NoId(props: { children?: any }) {
  return <div>{props.children}</div>;
}

class Frame extends Component<{ children?: any }> {
  render() {
    return (
      <section>
        <Leaf tag="in-class" />
        {this.props.children}
      </section>
    );
  }
}

export default function Fixture() {
  return (
    <>
      <Group name="outer">
        <Leaf tag="a" />
        <Group name="inner">
          <Leaf tag="b" />
        </Group>
      </Group>
      <NoId>
        <Leaf tag="c" />
      </NoId>
      <Frame>
        <Leaf tag="d" />
        <>
          <Leaf tag="e" />
          <Leaf tag="f" />
        </>
      </Frame>
      <Fragment>
        <Leaf tag="g" />
      </Fragment>
    </>
  );
}
