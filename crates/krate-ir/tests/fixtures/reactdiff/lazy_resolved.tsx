import { lazy, Suspense } from "react";

function Panel(props: { title: string }) {
  return <section className="panel">{props.title}</section>;
}

// A thenable that settles inside `then` resolves during the render.
const Ready = lazy(() => ({ then: (resolve: any) => resolve({ default: Panel }) }) as any);

export default function Fixture() {
  return (
    <main>
      <Ready title="outside" />
      <Suspense fallback={<p>loading</p>}>
        <Ready title="inside" />
      </Suspense>
    </main>
  );
}
