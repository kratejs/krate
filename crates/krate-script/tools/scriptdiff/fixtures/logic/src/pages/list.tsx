import { createSignal } from '@krate/runtime';

export default function List() {
  const [items, setItems] = createSignal([
    { id: 1, name: 'one', done: false },
    { id: 2, name: 'two', done: true },
    { id: 3, name: 'three', done: false },
  ]);
  const [next, setNext] = createSignal(4);
  const [picked, setPicked] = createSignal(0);
  const add = () => {
    setItems([...items(), { id: next(), name: 'item ' + next(), done: false }]);
    setNext(next() + 1);
  };
  const toggle = (id: number) => setItems(items().map((it) => (it.id === id ? { ...it, done: !it.done } : it)));
  const remove = (id: number) => setItems(items().filter((it) => it.id !== id));
  return (
    <main>
      <h1>List</h1>
      <button id="add" onClick={add}>add</button>
      <button id="reverse" onClick={() => setItems([...items()].reverse())}>reverse</button>
      <button id="rotate" onClick={() => setItems([...items().slice(1), ...items().slice(0, 1)])}>rotate</button>
      <button id="clear" onClick={() => setItems([])}>clear</button>
      <p id="count">{items().length} items, picked {picked()}</p>
      <ul id="rows">
        {items().map((it, i) => (
          <li key={it.id} class={it.done ? 'done' : 'open'} data-picked={picked() === it.id}>
            <svg class="mark" width="10" height="10" viewBox="0 0 10 10" stroke-width="2" dangerouslySetInnerHTML={{ __html: '<path d="M1 5h8"></path><circle cx="5" cy="5" r="2"></circle>' }} />
            <span class="idx">{i}</span> <input class="note" placeholder={'note ' + it.id} />
            <button class="toggle" onClick={() => toggle(it.id)}>{it.done ? 'done' : 'open'}</button>
            <button class="pick" onClick={() => setPicked(it.id)}>pick</button>
            <button class="rm" onClick={() => remove(it.id)}>x</button>
            {it.done ? <b>finished {it.name}</b> : it.name}
            {it.id > 3 && <em>new</em>}
          </li>
        ))}
      </ul>
      <ol id="plain">
        {items().map((it) => (
          <li>{it.name}</li>
        ))}
      </ol>
    </main>
  );
}
