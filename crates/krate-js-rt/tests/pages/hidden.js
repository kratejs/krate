const out = document.createElement('div');
out.innerHTML = '<div style="position:relative"><div id="h" style="display:none"><span id="in" style="display:inline-block;width:40px;height:20px">x</span></div></div>';
document.body.appendChild(out);
const el = document.getElementById('in');
const hide = document.getElementById('h');
const say = () => {
  const r = el.getBoundingClientRect();
  console.log(el.offsetParent === null, el.offsetWidth, el.offsetHeight, el.clientWidth, el.scrollWidth, r.width, r.top, el.getClientRects().length);
};
say();
hide.style.display = 'block';
say();
hide.style.display = 'none';
say();
