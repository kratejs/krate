// Observers of elements that left the document: they work again when one is
// back, and do not outlive what they watch.
const frame = () => new Promise((ok) => requestAnimationFrame(() => setTimeout(ok, 5)));
const box = (name) => {
  const e = document.createElement('div');
  e.style.cssText = 'width: 40px; height: 20px';
  new IntersectionObserver((l) => l.forEach((x) => name && console.log(name, 'seen', x.isIntersecting))).observe(e);
  new ResizeObserver((l) => l.forEach((x) => name && console.log(name, 'size', x.contentRect.width))).observe(e);
  return e;
};
(async () => {
  const kept = box('kept');
  document.body.prepend(kept);
  await frame();
  await frame();
  kept.remove();
  await frame();
  await frame();
  console.log('back');
  document.body.prepend(kept);
  await frame();
  await frame();
  await frame();
  kept.remove();
  for (let i = 0; i < 40; i++) {
    const e = box('');
    document.body.prepend(e);
    if (i % 10 === 9) await frame();
    e.remove();
  }
  await frame();
  await frame();
  console.log('done');
})();
