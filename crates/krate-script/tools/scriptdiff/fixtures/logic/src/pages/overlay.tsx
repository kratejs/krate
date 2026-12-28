import { createSignal, createRef, onMount } from '@krate/runtime';

// The top layer: popovers (auto, manual, nested, popovertarget buttons,
// light dismiss, Escape, beforetoggle and toggle) and dialogs (show,
// showModal, close with a return value, cancel, Escape, focus on open and
// back on close, inert content behind a modal).
export default function Overlay() {
  const [log, setLog] = createSignal('');
  const menu = createRef();
  const sub = createRef();
  const tip = createRef();
  const dialog = createRef();
  const say = (line) => setLog(log() ? log() + ' | ' + line : line);

  onMount(() => {
    for (const [name, el] of [
      ['menu', menu.current],
      ['sub', sub.current],
      ['tip', tip.current],
    ]) {
      el.addEventListener('beforetoggle', (e) => say(name + ' before ' + e.oldState + '>' + e.newState));
      el.addEventListener('toggle', (e) => say(name + ' toggle ' + e.newState + ' ' + el.matches(':popover-open')));
    }
    // A listener may keep a popover closed.
    tip.current.addEventListener('beforetoggle', (e) => {
      if (e.newState === 'open' && log().includes('veto')) e.preventDefault();
    });
    dialog.current.addEventListener('cancel', () => say('dialog cancel'));
    dialog.current.addEventListener('close', () => say('dialog close ' + dialog.current.returnValue));
  });

  function openTip() {
    tip.current.showPopover();
    say('tip open ' + tip.current.matches(':popover-open'));
  }

  function veto() {
    say('veto');
    tip.current.togglePopover(true);
  }

  function modal() {
    dialog.current.showModal();
    say('modal ' + dialog.current.open + ' ' + dialog.current.matches(':modal') + ' ' + (document.activeElement && document.activeElement.id));
  }

  function closeDialog() {
    dialog.current.close('done');
    say('closed ' + dialog.current.returnValue + ' ' + (document.activeElement && document.activeElement.id));
  }

  return (
    <main>
      <h1>Overlays</h1>
      <button id="menu-btn" popovertarget="menu">Menu</button>
      <div id="menu" popover="auto" ref={menu}>
        <p>Menu body</p>
        <button id="sub-btn" popovertarget="sub" popovertargetaction="show">More</button>
        <div id="sub" popover ref={sub}>
          <button id="sub-item">Sub item</button>
        </div>
      </div>
      <div id="tip" popover="manual" ref={tip}>
        Tip
      </div>
      <button id="tip-btn" onClick={openTip}>Tip</button>
      <button id="tip-hide" popovertarget="tip" popovertargetaction="hide">Hide tip</button>
      <button id="veto" onClick={veto}>Veto</button>
      <button id="modal-btn" onClick={modal}>Modal</button>
      <dialog id="dialog" ref={dialog}>
        <p>Dialog body</p>
        <input id="dialog-field" />
        <button id="dialog-close" onClick={closeDialog}>Close</button>
      </dialog>
      <p id="outside">Outside</p>
      <p id="log">{log()}</p>
    </main>
  );
}
