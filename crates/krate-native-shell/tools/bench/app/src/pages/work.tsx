import { createSignal, createEffect } from '@krate/runtime';

export default function Work() {
  const [count, setCount] = createSignal(0);
  const [seen, setSeen] = createSignal(0);
  const [text, setText] = createSignal('');
  const [rows, setRows] = createSignal([]);
  const [menu, setMenu] = createSignal(false);
  createEffect(() => {
    setSeen(count() * 2);
  });
  const fill = () => setRows(Array.from({ length: 1000 }, (_, i) => ({ id: i, name: 'Row ' + i })));
  return (
    <main style="font: 16px sans-serif; padding: 20px">
      <button id="count" style="width: 200px; height: 40px" onClick={() => setCount(count() + 1)}>
        Add one
      </button>
      <p id="counted">{count()}</p>
      <p id="seen">{seen()}</p>
      <input
        id="field"
        style="width: 900px; height: 40px"
        value={text()}
        onInput={(e) => setText(e.currentTarget.value)}
      />
      <p id="typed">{text()}</p>
      <button id="open" style="width: 200px; height: 40px" onClick={() => document.getElementById('dialog').showModal()}>
        Open the dialog
      </button>
      <button id="more" style="width: 200px; height: 40px" onClick={() => setMenu(!menu())}>
        Open the menu
      </button>
      {menu() && (
        <ul id="menu" style="position: absolute; left: 400px; top: 300px; width: 300px; background: #ddeeff; box-shadow: 0 4px 16px #0004">
          <li>New</li>
          <li>Open</li>
          <li>Save</li>
          <li>Close</li>
        </ul>
      )}
      <dialog id="dialog" style="width: 400px; height: 200px; background: #ffeedd">
        <p>Save the changes?</p>
        <button id="close" onClick={() => document.getElementById('dialog').close()}>Close</button>
      </dialog>
      <button id="fill" onClick={fill}>Fill</button>
      <button id="empty" onClick={() => setRows([])}>Empty</button>
      <ul id="rows">
        {rows().map((r) => (
          <li key={r.id}>{r.name}</li>
        ))}
      </ul>
      <div id="raw"></div>
    </main>
  );
}
