import { lazy, Suspense, useId } from "react";

function Labeled(props: { text: string }) {
  const id = useId();
  return <p id={id}>{props.text}</p>;
}

const Pending = lazy(() => Promise.resolve({ default: Labeled }));

export default function Fixture() {
  return (
    <div>
      <Suspense fallback={<Labeled text="unused fallback" />}>
        <Labeled text="content" />
      </Suspense>
      <Suspense fallback={<Labeled text="shown fallback" />}>
        <Labeled text="discarded" />
        <Pending text="pending" />
      </Suspense>
      <Labeled text="after" />
    </div>
  );
}
