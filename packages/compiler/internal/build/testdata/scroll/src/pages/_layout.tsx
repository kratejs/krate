// The root layout: no smooth scroll. /k/* gets a Krate root instance from its
// layout; /island mounts one from a Preact island.
export default function Root(props: { children?: any }) {
  return <div class="app">{props.children}</div>;
}
