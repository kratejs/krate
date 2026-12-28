import { Fragment, useEffect, useMemo, useState } from 'react';
const ALL = [{ id: 'a', g: 'x' }, { id: 'b', g: 'x' }, { id: 'c', g: 'y' }, { id: 'd', g: 'z' }];
// Which effects ran and stopped, whatever the order between siblings.
const ran = [];
function Name({ id, before }) {
  const both = useMemo(() => before + '>' + id, [before, id]);
  useEffect(() => {
    ran.push('run ' + both);
    return () => { ran.push('stop ' + both); };
  }, [both]);
  return <i title={before}>{both}</i>;
}
export default function Page() {
  const [q, setQ] = useState('');
  const [user, setUser] = useState({ name: { first: 'ann' } });
  const rows = useMemo(() => ALL.filter(r => !q || q.includes(r.id)).sort((a, b) => q.indexOf(a.id) - q.indexOf(b.id)), [q]);
  const groups = rows.map(r => ({ id: r.id, items: rows }));
  useEffect(() => { if (q === 'gone') setUser(null); }, [q]);
  return <main>
    <ul>{rows.map((r, i) => <li key={r.id} data-before={i > 0 ? rows[i - 1].id : '-'}>
      {i === 0 || rows[i - 1].g !== r.g ? <b>{r.g}</b> : null}
      <span title={i > 0 ? rows[i - 1].id : 'first'}>{r.id}{i > 0 ? rows[i - 1].id : '-'}</span>
      <Name id={r.id} before={i > 0 ? rows[i - 1].id : '-'} />
    </li>)}</ul>
    {groups.map((g, gi) => <p key={g.id}>{groups[gi].items.map((r, i) => <Fragment key={r.id}>{i > 0 ? groups[gi].items[i - 1].id : '-'}{r.id} </Fragment>)}</p>)}
    <div>{user ? <Name id={user.name.first} before={q} /> : null}</div>
    <Fragment key={q}>{user ? <em>{user.name.first}</em> : 'nobody'}</Fragment>
    <button id="ran" onClick={() => { window.__log.push(ran.splice(0).sort().join()); }}>ran</button>
    <button id="one" onClick={() => setQ('c')}>one</button>
    <button id="back" onClick={() => setQ('dba')}>back</button>
    <button id="none" onClick={() => setQ('gone')}>none</button>
    <button id="out" onClick={() => { setUser(null); setQ('c'); }}>out</button>
    <button id="all" onClick={() => { setUser({ name: { first: 'bob' } }); setQ(''); }}>all</button>
  </main>;
}
