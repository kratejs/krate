(async () => {
  const r = await fetch('data.json');
  console.log(r.ok, r.status, r.headers.get('content-type'));
  console.log((await r.json()).name);
  const t = await (await fetch('/missing.txt')).status;
  console.log(t);
  const body = (await fetch('data.json')).body.getReader();
  const { value } = await body.read();
  console.log(value.length > 0, new TextDecoder().decode(value).trim());
  const c = new AbortController();
  const p = fetch('data.json', { signal: c.signal });
  c.abort();
  await p.catch((e) => console.log(e.name));
  console.log(btoa('abc'), atob('YWJj'), Date.now(), performance.now() >= 0);
})();
