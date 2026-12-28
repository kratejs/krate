import { Component, lazy, Suspense } from "react";

class Card extends Component<{ text: string }> {
  render() {
    return <article>{this.props.text}</article>;
  }
}

const LazyCard = lazy(() => ({ then: (resolve: any) => resolve({ default: Card }) }) as any);
const Broken = lazy(() => ({ then: (_: any, reject: any) => reject(new Error("load failed")) }) as any);

function Bomb(): any {
  throw new Error("render failed");
}

export default function Fixture() {
  return (
    <div>
      <LazyCard text="class via lazy" />
      <Suspense fallback={<p>broken module</p>}>
        <Broken />
      </Suspense>
      <Suspense fallback={<p>render error</p>}>
        <p>before</p>
        <Bomb />
      </Suspense>
    </div>
  );
}
