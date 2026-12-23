import { createSignal, createRef } from '@krate/runtime';

// Module state, constraint validation, select() with execCommand('copy'),
// and requestIdleCallback.
let checks = 0;

export default function Checks() {
  const [log, setLog] = createSignal('');
  const email = createRef();
  const code = createRef();
  const form = createRef();
  const say = (line) => setLog(log() ? log() + ' | ' + line : line);

  function check() {
    checks += 1;
    const ok = form.current.checkValidity();
    say(checks + ' ' + ok + ' ' + email.current.validity.valueMissing + ' ' + email.current.validity.typeMismatch + ' ' + code.current.validity.patternMismatch + ' [' + email.current.validationMessage + ']');
  }

  function custom() {
    code.current.setCustomValidity(code.current.validity.customError ? '' : 'Not this one');
    say('custom ' + code.current.validity.customError + ' ' + code.current.checkValidity() + ' [' + code.current.validationMessage + ']');
  }

  async function copy() {
    code.current.focus();
    code.current.select();
    const done = document.execCommand('copy');
    say('copy ' + done + ' ' + (await navigator.clipboard.readText()));
  }

  function idle() {
    say('idle asked');
    requestIdleCallback((d) => say('idle ' + d.didTimeout + ' ' + typeof d.timeRemaining()));
  }

  return (
    <main>
      <form ref={form} onSubmit={(e) => e.preventDefault()}>
        <input id="email" type="email" required ref={email} />
        <input id="code" pattern="[a-z]{3}" defaultValue="abc" ref={code} />
      </form>
      <button id="check" onClick={check}>Check</button>
      <button id="custom" onClick={custom}>Custom</button>
      <button id="copy" onClick={copy}>Copy</button>
      <button id="idle" onClick={idle}>Idle</button>
      <p id="log">{log()}</p>
    </main>
  );
}
