import { createSignal, createRef, onMount } from '@krate/runtime';

export default function Form() {
  const [text, setText] = createSignal('start');
  const [on, setOn] = createSignal(false);
  const [keys, setKeys] = createSignal('');
  const [sent, setSent] = createSignal('');
  const [refs, setRefs] = createSignal('');
  const [size, setSize] = createSignal('s');
  const box = createRef();
  // Callback refs: one on an element of the page, one on an element of a
  // branch, which binds and unbinds as the branch shows and hides.
  let tagged = null;
  const note = (line) => setRefs(refs() + line + ' ');
  onMount(() => note('mounted ' + (tagged ? tagged.id : 'none')));
  const onKey = (e) => {
    setKeys(keys() + e.key + (e.shiftKey ? '!' : '') + ' ');
    if (e.key === 'Enter') {
      e.preventDefault();
      setSent(text());
      setText('');
    }
  };
  return (
    <main>
      <h1>Form</h1>
      <input id="text" ref={box} value={text()} onInput={(e) => setText(e.target.value.toUpperCase())} onKeyDown={onKey} />
      <input id="check" type="checkbox" checked={on()} onChange={(e) => setOn(e.currentTarget.checked)} />
      <input id="locked" value="fixed" onChange={() => {}} />
      <button id="focus" onClick={() => box.current.focus()}>focus</button>
      <button id="reset" onClick={() => { setText(''); setOn(false); }}>reset</button>
      <div id="outer" onClick={() => setKeys(keys() + 'outer ')} onClickCapture={() => setKeys(keys() + 'capture ')}>
        <button id="inner" onClick={() => setKeys(keys() + 'inner ')}>inner</button>
        <button id="stop" onClick={(e) => { e.stopPropagation(); setKeys(keys() + 'stop '); }}>stop</button>
      </div>
      <p id="text-out">{text()}</p>
      <p id="on" hidden={!on()}>{on() ? 'on' : 'off'}</p>
      <p id="keys">{keys()}</p>
      <p id="tagged" ref={(el) => { tagged = el; note('bind ' + el.tagName); }}>tagged</p>
      {on() ? <b id="branch" ref={(el) => note(el ? 'in ' + el.id : 'out')}>branch</b> : null}
      <p id="refs">{refs()}</p>
      <fieldset id="sizes">
        <input id="size-s" type="radio" name="size" value="s" checked={size() === 's'} onChange={(e) => setSize(e.currentTarget.value)} />
        <input id="size-m" type="radio" name="size" value="m" disabled />
        <input id="size-l" type="radio" name="size" value="l" checked={size() === 'l'} onChange={(e) => setSize(e.currentTarget.value)} onClick={() => note('click l')} />
        <input id="size-x" type="radio" name="size" value="x" checked={size() === 'x'} onChange={(e) => setSize(e.currentTarget.value)} />
        <input id="other" type="radio" name="other" value="o" />
      </fieldset>
      <p id="size">{size()}</p>
      <p id="sent" style={{ color: on() ? 'red' : 'blue', fontWeight: sent() ? 700 : null }}>{sent()}</p>
    </main>
  );
}
