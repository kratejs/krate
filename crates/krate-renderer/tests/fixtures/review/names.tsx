const $h = 42;
function Child({ $h }) {
  return <b>{$h}</b>;
}
export default function Page() {
  return <div><Child $h={$h} /></div>;
}
