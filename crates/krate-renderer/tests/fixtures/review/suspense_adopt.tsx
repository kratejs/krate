import { Suspense, useId, useLayoutEffect } from 'react';
function Fallback() {
  const id = useId();
  useLayoutEffect(() => { document.title = 'unexpected'; }, []);
  return <p id={id}>waiting</p>;
}
function Field() {
  return <input data-preserve="yes" defaultValue="server" />;
}
export default function Page() {
  return <Suspense fallback={<Fallback />}><Field /></Suspense>;
}
