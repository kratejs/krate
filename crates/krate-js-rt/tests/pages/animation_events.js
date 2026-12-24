// The events of CSS animations and transitions, in order, with their values.
const sheet = document.createElement('style');
sheet.textContent = `
  @keyframes k { from { width: 10px } to { width: 20px } }
  @keyframes k2 { to { height: 30px } }
  .b { width: 10px; height: 10px }
  .before::before { content: 'x'; animation: k .02s }
`;
document.head.appendChild(sheet);
const box = (id, style) => {
  const el = document.createElement('div');
  el.id = id;
  el.className = 'b';
  el.style.cssText = style || '';
  document.body.appendChild(el);
  return el;
};
const waiting = [];
const said = (e) => {
  const name = e.animationName === undefined ? e.propertyName : e.animationName;
  // Times that depend on the frames are left out.
  const timed = e.type.endsWith('cancel') || e.target.id === 'back';
  console.log(e.type, e.target.id + e.pseudoElement, name + (timed ? '' : ' ' + Math.round(e.elapsedTime * 1000)));
  for (const w of waiting.splice(0)) {
    if (w.type === e.type && w.id === e.target.id && --w.times === 0) w.ok();
    else waiting.push(w);
  }
};
const types = ['animationstart', 'animationiteration', 'animationend', 'animationcancel', 'transitionrun', 'transitionstart', 'transitionend', 'transitioncancel'];
for (const type of types) document.addEventListener(type, said);
const until = (type, el, times) => new Promise((ok) => waiting.push({ type, id: el.id, times: times || 1, ok }));
const rest = (ms) => new Promise((ok) => setTimeout(ok, ms || 40));
const read = (el) => getComputedStyle(el).width;
(async () => {
  let frames = 2000;
  const frame = () => frames-- && requestAnimationFrame(frame);
  frame();
  const a = box('delay', 'animation: k .02s .01s, k2 .02s .1s');
  a.onanimationend = (e) => console.log('handler', e.animationName, e.bubbles, e.cancelable, e instanceof AnimationEvent);
  await until('animationend', a, 2);
  await until('animationend', box('negative', 'animation: k .04s -.01s'));
  const none = box('none', 'animation: k 0s forwards');
  await until('animationend', none);
  console.log(read(none));
  none.style.color = 'red';
  await rest();
  console.log(read(none));
  await until('animationend', box('thrice', 'animation: k .06s 3'));
  const hide = box('hidden', 'animation: k 1s');
  await until('animationstart', hide);
  hide.style.display = 'none';
  await until('animationcancel', hide);
  hide.style.display = '';
  await until('animationstart', hide);
  hide.style.animationName = 'none';
  await until('animationcancel', hide);
  const t = box('both', 'transition: all .04s');
  read(t);
  await rest(20);
  t.style.width = '50px';
  t.style.height = '50px';
  await until('transitionend', t, 2);
  t.style.transition = 'width 0s';
  t.style.width = '10px';
  await rest();
  const back = box('back', 'transition: width 5s linear');
  read(back);
  await rest(20);
  back.style.width = '110px';
  await until('transitionstart', back);
  await rest(30);
  back.style.width = '10px';
  await until('transitionend', back);
  back.style.width = '60px';
  await until('transitionstart', back);
  back.style.display = 'none';
  await until('transitioncancel', back);
  const pseudo = box('pseudo');
  pseudo.classList.add('before');
  await until('animationend', pseudo);
  console.log('done');
})();
