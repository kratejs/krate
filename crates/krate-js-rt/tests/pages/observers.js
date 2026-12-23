const io = new IntersectionObserver((entries) => {
  for (const e of entries) console.log('io', e.target.id, e.isIntersecting, e.intersectionRatio);
}, { rootMargin: '0px' });
io.observe(document.getElementById('box'));
io.observe(document.getElementById('far'));
const ro = new ResizeObserver((entries) => {
  for (const e of entries) console.log('ro', e.target.id, e.contentRect.width, e.contentRect.height, e.borderBoxSize[0].inlineSize, e.contentRect.x);
});
ro.observe(document.getElementById('box'));
console.log('observing');
setTimeout(() => { scrollTo(0, 3000); document.getElementById('box').style.width = '200px'; }, 100);
