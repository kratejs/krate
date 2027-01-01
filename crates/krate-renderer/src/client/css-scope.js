// The markup helpers of a CSS scope whose parts are in other components
// (the bundler's scope rewrite). They return what the server render's
// helpers return (krate-ir lower/host/css_scope.rs), so the browser
// builds the markup it adopts.
function cssToken(s) {
  let t = '';
  for (const ch of String(s)) {
    const l = ch.toLowerCase();
    t += l.length === 1 && /[a-z0-9]/.test(l) ? l : '-';
  }
  t = t.replace(/^-+|-+$/g, '');
  return t || 'x';
}

function cssPrim(v) {
  return typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' ? String(v) : undefined;
}

export function cssScope(scope, d, token, props, label) {
  if (!scope || !d) return scope;
  const k = d.k, c = d.c, tok = String(token);
  let initial = d.i;
  let flags = [];
  if (props) {
    let chosen = props.defaultValue;
    if (chosen === undefined) chosen = props.value;
    if (Array.isArray(chosen)) flags = chosen.map(cssPrim).filter((v) => v !== undefined);
    else if (cssPrim(chosen) !== undefined) initial = cssPrim(chosen);
    else if (props.defaultOpen === true) initial = k === 'toggle' ? 'true' : undefined;
  }
  if (k === 'flags' && initial) {
    flags.push(initial);
    initial = undefined;
  }
  const lbl = cssPrim(label);
  const choice = k === 'choice' || k === 'group' || k === 'range';
  const opt = (v) => (v === undefined || v === null ? 'on' : cssPrim(v));
  const radioId = (o) => tok + '-r-' + cssToken(o);
  const checkId = (o) => (k === 'toggle' ? tok + '-c' : tok + '-c-' + cssToken(o));
  const panelId = (o) => tok + '-p-' + cssToken(o);
  const off = (o) => !!d.d && d.d.includes(o);
  const hidden = (a) => {
    if (d.n) a.name = d.n;
    if (d.tr) {
      a['aria-hidden'] = 'true';
      a.tabindex = '-1';
    }
    return a;
  };
  const join = (user, own) => (cssPrim(user) && String(user).trim() ? user + ' ' + own : own);
  scope.$root = () => {
    const a = { class: c, style: 'display:contents' };
    if (d.kz) a['data-kz'] = d.kz;
    return a;
  };
  scope.$sentinel = () => {
    if (k === 'group') {
      const a = hidden({ type: 'radio', class: 'krc-h ' + c + '-r-x', name: tok + '-r', id: radioId(''), value: '' });
      if (d.nr) a['data-ka'] = 'x';
      if (initial === '') a.defaultChecked = true;
      return a;
    }
    if (k === 'toggle') {
      const a = hidden({ type: 'checkbox', class: 'krc-h ' + c + '-c', name: checkId('on'), id: checkId('on') });
      if (initial === 'true') a.defaultChecked = true;
      return a;
    }
    return null;
  };
  // The first kind of part that asks for an option's input renders it: a
  // trigger, or the panel of an option no trigger rendered before it.
  const owners = new Map();
  const input = (v, panel) => {
    const o = opt(v);
    if (o === undefined || k === 'toggle' || (panel && o === '' && k === 'group')) return null;
    if (!owners.has(o)) owners.set(o, panel);
    if (owners.get(o) !== panel) return null;
    if (initial === undefined) initial = o;
    let a;
    if (choice) {
      a = hidden({ type: 'radio', class: 'krc-h ' + c + '-r-' + cssToken(o), name: tok + '-r', id: radioId(o), value: o });
      if (initial === o) a.defaultChecked = true;
    } else {
      a = hidden({ type: 'checkbox', class: 'krc-h ' + c + '-c-' + cssToken(o), name: checkId(o), id: checkId(o), value: o });
      if (flags.includes(o)) a.defaultChecked = true;
    }
    if (off(o)) a.disabled = true;
    return a;
  };
  scope.$radio = (v) => input(v, false);
  scope.$own = (v) => input(v, true);
  const label_ = (v, alt, slot) => {
    const o = opt(v);
    if (o === undefined) return null;
    if (alt && (k !== 'group' || o === '')) return null;
    const a = { [slot ? 'data-kfor' : 'for']: alt ? radioId('') : choice ? radioId(o) : checkId(o) };
    if (!alt && off(o)) a['aria-disabled'] = 'true';
    if (d.tr) {
      a['data-ka'] = alt ? 'a' : 't';
      a.role = d.tr;
      if (d.hp) a['aria-haspopup'] = d.hp;
      if (d.se) a['aria-expanded'] = alt || initial === o ? 'true' : 'false';
      if (choice) a['aria-controls'] = panelId(o);
    }
    return a;
  };
  scope.$label = (v, slot) => label_(v, false, slot);
  scope.$alt = (v) => label_(v, true);
  scope.$cls = (v, user) => join(user, k === 'toggle' ? c + '-t' : c + '-t-' + cssToken(opt(v) || ''));
  scope.$altCls = (v, user) => {
    const t = cssToken(opt(v) || '');
    return join(user, k === 'toggle' ? c + '-t' : c + '-t-' + t + ' ' + c + '-ta-' + t);
  };
  scope.$close = (slot) => {
    const a = { [slot ? 'data-kfor' : 'for']: k === 'toggle' ? checkId('on') : radioId('') };
    if (d.tr) {
      a['data-ka'] = 'c';
      a.role = d.it || 'button';
    }
    return a;
  };
  scope.$closeCls = (user) => join(user, k === 'toggle' ? c + '-t' : c + '-t-x');
  scope.$wrap = (v) => {
    if (k === 'toggle') return c + (v === false ? '-n-on' : '-p-on');
    return c + '-p-' + cssToken(opt(v) || '');
  };
  scope.$live = (user) => ({ class: join(user, 'krc-live') });
  scope.$panel = (v) => {
    const a = {};
    if (!d.nr) return a;
    a.id = panelId(opt(v) || '');
    a['data-ka'] = 'p';
    const pr = d.pr;
    if (pr) {
      a.role = pr;
      if (d.m && (pr === 'dialog' || pr === 'alertdialog')) a['aria-modal'] = 'true';
      if (pr === 'dialog' || pr === 'alertdialog' || pr === 'menu') {
        a.tabindex = '-1';
        if (lbl) a['aria-label'] = lbl;
      }
    }
    return a;
  };
  return scope;
}
