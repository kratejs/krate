export default function Sections(props: { prefix: string }) {
  return (
    <div>
      {[1, 2, 3, 4].map((i) => (
        <section id={`s${i}`} class="snap" style="height: 100vh; border-top: 1px solid #ccc">
          {props.prefix} section {i}
        </section>
      ))}
    </div>
  );
}
