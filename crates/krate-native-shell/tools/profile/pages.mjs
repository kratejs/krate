/**
 * The pages the shell is trained on (scripts/native-shell-profile.mjs): what
 * apps are made of, in plain files, so that no app has to be built first. They
 * have the ids that tools/bench/page.js works with.
 */

const many = (n, make) => Array.from({ length: n }, (_, i) => make(i)).join('');
const page = (title, css, body, script = '') =>
  `<!doctype html><html lang="en" data-theme="light"><head><meta charset="utf-8"><title>${title}</title><style>${css}</style></head><body>${body}<script>${script}</script></body></html>`;

const words = 'signals render pages without waiting for layout because every block knows its own size and style before the first frame appears on screen'.split(' ');
const text = (seed, n) => many(n, (i) => {
  const w = words[(seed * 7 + i * i + i * 3) % words.length];
  if ((seed + i) % 17 === 5) return `<code>${w}()</code> `;
  if ((seed + i) % 23 === 7) return `<a href="#s${seed % 20}">${w}</a> `;
  return (seed + i) % 29 === 11 ? `<strong>${w}</strong> ` : `${w} `;
});
const code = (seed) => many(14, (i) => `<span class="k">const</span> <span class="n">value${(seed * i) % 97}</span> = <span class="f">create</span>(<span class="s">'${words[(seed + i) % words.length]}'</span>, ${i * seed}); <span class="c">// ${words[(seed + i * 5) % words.length]}</span>\n`);

const article = page('Article', `
:root { --bg: #fff; --fg: #1b1f27; --soft: #5a6372; --line: #e3e6ec; --accent: #3355dd; --panel: #f6f7fa; --blur: 12px }
:root[data-theme='dark'] { --bg: #101319; --fg: #e8ebf1; --soft: #98a2b3; --line: #262c37; --accent: #8fa6ff; --panel: #181d26 }
* { box-sizing: border-box }
body { margin: 0; background: var(--bg); color: var(--fg); font: 16px/1.65 system-ui, sans-serif }
a { color: var(--accent); text-decoration: underline }
header { position: sticky; top: 0; z-index: 10; height: 56px; display: flex; align-items: center; gap: 24px; padding: 0 24px;
  background: color-mix(in srgb, var(--bg) 72%, transparent); backdrop-filter: blur(var(--blur)) saturate(1.4); border-bottom: 1px solid var(--line) }
header nav { display: flex; gap: 16px; flex: 1 }
.page { display: grid; grid-template-columns: 240px minmax(0, 1fr) 200px; gap: 32px; max-width: 1280px; margin: 0 auto; padding: 24px }
.side, .toc { position: sticky; top: 80px; align-self: start; max-height: calc(100vh - 104px); overflow: auto; font-size: 14px }
.side a, .toc a { display: block; padding: 4px 10px; border-radius: 6px; color: var(--soft); text-decoration: none }
.side a:hover, .toc a.active { background: var(--panel); color: var(--accent) }
.toc { padding-left: 24px } .toc svg { position: absolute; left: 0; top: 0 }
h1 { font-size: 40px; line-height: 1.15; letter-spacing: -0.02em } h2 { margin-top: 48px; font-size: 26px; scroll-margin-top: 72px }
code { font: 0.9em ui-monospace, monospace; background: var(--panel); border-radius: 4px; padding: 2px 5px }
pre { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 16px; overflow: auto; font: 13px/20px ui-monospace, monospace }
.k { color: #a33bc2 } .n { color: #2b6cb0 } .f { color: #b7791f } .s { color: #2f855a } .c { color: #8a94a6; font-style: italic }
table { width: 100%; border-collapse: collapse; font-size: 14px } td, th { border-bottom: 1px solid var(--line); padding: 8px 10px; text-align: left }
tbody tr:nth-child(even) { background: var(--panel) }
.cards { display: flex; flex-wrap: wrap; gap: 16px } .card { flex: 1 1 200px; padding: 16px; border-radius: 12px; border: 1px solid var(--line);
  background: linear-gradient(135deg, var(--panel), var(--bg)); box-shadow: 0 2px 10px rgb(0 0 0 / 0.08); transition: transform 0.15s }
.card:hover { transform: translateY(-2px) } blockquote { margin: 16px 0; padding: 4px 16px; border-left: 3px solid var(--accent); color: var(--soft) }
@media (max-width: 900px) { .page { grid-template-columns: 1fr } .toc, .side { display: none } }`,
`<header><b>Article</b><nav>${many(5, (i) => `<a href="#s${i}">${words[i]}</a>`)}</nav><button id="now">Theme</button></header>
<div class="page"><aside class="side">${many(48, (i) => `<a href="#s${i % 20}">${words[i % words.length]} ${words[(i * 3) % words.length]}</a>`)}</aside><main><h1>${text(3, 7)}</h1>
${many(20, (i) => `<h2 id="s${i}">${text(i + 2, 4)}</h2><p>${text(i * 3 + 1, 60)}</p><p>${text(i * 5 + 2, 45)}</p>
${i % 3 === 0 ? `<pre>${code(i + 3)}</pre>` : ''}${i % 4 === 1 ? `<table><thead><tr><th>Name</th><th>Type</th><th>What it does</th></tr></thead><tbody>${many(24, (r) => `<tr><td><code>${words[(r + i) % words.length]}</code></td><td>${words[(r * 3) % words.length]}</td><td>${text(r + i, 9)}</td></tr>`)}</tbody></table>` : ''}
${i % 4 === 2 ? `<ul>${many(6, (r) => `<li>${text(r * i, 11)}</li>`)}</ul><blockquote>${text(i, 24)}</blockquote>` : ''}${i % 5 === 3 ? `<div class="cards">${many(4, (r) => `<div class="card"><b>${words[r + i]}</b><p>${text(r + i, 12)}</p></div>`)}</div>` : ''}`)}
</main><nav class="toc"><svg width="20" height="700"><path id="mark" d="M4 6V200l12 16V500l-12 16V690" fill="none" stroke="#35d" stroke-width="2"/></svg>${many(20, (i) => `<a href="#s${i}">${text(i + 2, 3).replace(/<[^>]*>/g, '')}</a>`)}</nav></div>`,
`const heads = [...document.querySelectorAll('h2')], links = [...document.querySelectorAll('.toc a')], mark = document.getElementById('mark');
new IntersectionObserver(() => {}, { rootMargin: '-56px 0px -60% 0px' }).observe(heads[0]);
new ResizeObserver(() => {}).observe(document.body);
addEventListener('scroll', () => {
  let now = 0;
  heads.forEach((h, i) => { if (h.getBoundingClientRect().top < 120) now = i; });
  links.forEach((a, i) => a.classList.toggle('active', i === now));
  mark.style.strokeDasharray = '40 900';
  mark.style.strokeDashoffset = String(-scrollY / 20);
}, { passive: true });`);

const work = page('Work', `
body { font: 16px sans-serif; padding: 20px } button { width: 200px; height: 40px; border-radius: 6px }
#field { width: 900px; height: 40px } dialog { width: 400px; height: 200px } li { padding: 2px }`,
`<button id="count">Add one</button><p id="counted">0</p><p id="seen">0</p><input id="field"><p id="typed"></p>
<label><input type="checkbox" checked> One</label> <label><input type="radio" name="r"> Two</label> <select><option>Three</option></select> <textarea>Four</textarea>
<button id="open">Open the dialog</button><dialog id="dialog"><p>Save the changes?</p><button>Close</button></dialog>
<button id="fill">Fill</button><button id="empty">Empty</button><ul id="rows"></ul><div id="raw"></div>`,
`const el = (id) => document.getElementById(id);
let n = 0;
el('count').addEventListener('click', () => { n++; el('counted').firstChild.data = n; el('seen').firstChild.data = 2 * n; });
el('field').addEventListener('input', (e) => { el('typed').textContent = e.currentTarget.value; });
el('open').addEventListener('click', () => el('dialog').showModal());
el('fill').addEventListener('click', () => el('rows').replaceChildren(...Array.from({ length: 1000 }, (_, i) => { const li = document.createElement('li'); li.textContent = 'Row ' + i; return li; })));
el('empty').addEventListener('click', () => el('rows').replaceChildren());`);

const list = page('List', `
body { margin: 0; font: 16px sans-serif } ul { margin: 0; padding: 0; list-style: none }
li { height: 32px; border-bottom: 1px solid #ccc; display: flex; gap: 16px; align-items: center }`,
`<ul id="rows"></ul>`,
`document.getElementById('rows').innerHTML = Array.from({ length: 5000 }, (_, i) => '<li><b>Row ' + i + '</b><span>The note of row ' + i + '</span></li>').join('');`);

const moving = page('Moving', `
.box { width: 90px; height: 90px; margin: 10px; border-radius: 12px; display: inline-block }
.box:nth-child(3n) { background: #3366cc; animation: turn 2s linear infinite }
.box:nth-child(3n + 1) { background: #cc6633; animation: slide 1.5s ease-in-out infinite alternate }
.box:nth-child(3n + 2) { background: #33aa66; animation: fade 1s linear infinite alternate }
@keyframes turn { to { transform: rotate(360deg) } } @keyframes slide { to { transform: translateX(40px) } } @keyframes fade { to { opacity: 0.2; background: #aa33aa } }`,
many(48, () => '<div class="box"></div>'));

export const pages = { article, work, list, moving };
