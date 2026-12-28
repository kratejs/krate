// The entries of the session: what a router is told on the way back.
const at = () => location.pathname + location.search + location.hash;
addEventListener('popstate', (e) => console.log('pop', JSON.stringify(e.state), at(), JSON.stringify(history.state)));
addEventListener('hashchange', (e) => console.log('hash', new URL(e.oldURL).hash, new URL(e.newURL).hash));
(async () => {
  const rest = () => new Promise((ok) => setTimeout(ok, 30));
  const first = history.length;
  history.scrollRestoration = 'manual';
  history.scrollRestoration = 'other';
  console.log(history.scrollRestoration);
  history.replaceState({ n: 0 }, '', at());
  history.pushState({ n: 1 }, '', '/one?x=1');
  history.pushState({ n: 2 }, '', '/one?x=1#part');
  console.log(history.length - first, at(), JSON.stringify(history.state));
  history.back();
  console.log('asked', JSON.stringify(history.state));
  await rest();
  history.go(-1);
  await rest();
  history.forward();
  await rest();
  history.pushState(null, '', '/two');
  console.log(history.length - first, at(), history.state);
  history.forward();
  await rest();
  history.go(-2);
  await rest();
})();
