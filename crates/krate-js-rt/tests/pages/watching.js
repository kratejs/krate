const make = (html) => {
  const t = document.createElement('template');
  t.innerHTML = html;
  const e = t.content.firstChild;
  document.body.insertBefore(e, document.body.firstChild);
  return e;
};
const item = (i) => `<p id="i${i}" style="margin:0;height:40px"></p>`;
const outer = make(`<section id="outer"><div id="list" style="height:100px;overflow:auto">${[0, 1, 2, 3, 4].map(item).join('')}</div></section>`);
const list = document.getElementById('list');
const seen = [];
const whole = (r) => `${r.target.id}:${r.isIntersecting}:${Math.round(r.intersectionRatio * 100)}`;
const io = new IntersectionObserver((all) => seen.push('window ' + all.map(whole).join(' ')), { threshold: [0, 0.5, 1] });
const inside = new IntersectionObserver((all) => seen.push('list ' + all.map(whole).join(' ')), { root: list, rootMargin: '0px 0px 20px 0px' });
const ro = new ResizeObserver((all) => seen.push('size ' + all.map((r) => `${r.target.id}:${r.contentRect.height}:${r.borderBoxSize[0].blockSize}`).join(' ')));
for (const e of list.children) {
  io.observe(e);
  inside.observe(e);
  ro.observe(e);
}
ro.observe(list, { box: 'border-box' });
const steps = [
  () => {},
  () => {},
  () => { list.scrollTop = 30; },
  () => { list.scrollTop = 31; },
  () => { list.children[1].style.height = '50px'; },
  () => { list.style.padding = '3px'; },
  () => { outer.style.display = 'none'; },
  () => { outer.style.display = ''; list.scrollTop = 31; },
  () => { io.unobserve(list.children[0]); ro.disconnect(); list.children[2].remove(); },
];
const step = (i) => {
  if (i > 0) console.log(i - 1, JSON.stringify(seen.splice(0)));
  if (i === steps.length) return;
  steps[i]();
  setTimeout(() => step(i + 1), 40);
};
step(0);
