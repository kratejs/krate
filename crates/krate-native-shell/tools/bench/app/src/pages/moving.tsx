import './moving.css';

export default function Moving() {
  return (
    <main>
      {Array.from({ length: 48 }, (_, i) => (
        <div class="box" key={i}></div>
      ))}
    </main>
  );
}
