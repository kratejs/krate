// Animations of scripts: the values they give at set times, their states,
// events and promises.
const box = document.createElement('div');
box.style.cssText = 'width: 10px; height: 10px; opacity: 0.5';
document.body.appendChild(box);
const shown = () => [getComputedStyle(box).opacity, getComputedStyle(box).width].join(' ');
(async () => {
  const x = box.animate([{ opacity: 0, width: '10px' }, { opacity: 1, width: '110px' }], { duration: 100, fill: 'forwards', id: 'x' });
  x.onfinish = (e) => console.log('event', e.type, e.currentTime);
  console.log(x.playState, x.pending, x.currentTime, shown(), x.id, x instanceof Animation);
  await x.ready;
  console.log('ready', x.pending, box.getAnimations().length, document.getAnimations()[0] === x);
  await x.finished;
  console.log('finished', x.playState, x.currentTime, shown());
  x.commitStyles();
  x.cancel();
  console.log(x.playState, x.currentTime, box.style.width, shown(), box.getAnimations().length);
  const effect = new KeyframeEffect(box, { opacity: [0, 1], easing: 'ease-in' }, { duration: 1000, delay: 100, composite: 'add' });
  const y = new Animation(effect, document.timeline);
  y.pause();
  y.currentTime = 600;
  console.log(y.playState, shown(), effect.getComputedTiming().progress.toFixed(3), effect.getKeyframes().map((k) => k.computedOffset + ' ' + k.easing).join(', '));
  effect.updateTiming({ fill: 'both', easing: 'steps(2)' });
  y.currentTime = 0;
  console.log(shown(), y.effect.getTiming().easing);
  y.finish();
  console.log(y.playState, y.currentTime, shown());
  try {
    box.animate({ opacity: 1 }, { easing: 'nope' });
  } catch (e) {
    console.log(e.name);
  }
  y.cancel();
  console.log(shown());
})();
