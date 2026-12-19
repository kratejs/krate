// Server action forms in Preact islands (Go's preactActionFormsJS): a
// server action proxy passed as a form's action renders as Krate's server
// renderer writes it, the action endpoint with method post and the
// attribute the runtime's submit listener looks for. The island's server
// render then posts without JavaScript, and in the browser the form posts
// to the action instead of navigating with a GET. A bound proxy has
// arguments the URL does not carry: it is left to the compat layer.
import { options } from 'preact';

if (!options.__krateActionForms) {
  options.__krateActionForms = true;
  const next = options.vnode;
  options.vnode = (v) => {
    const p = v.props;
    const f = p && v.type === 'form' ? p.action : null;
    if (typeof f === 'function' && typeof f.$$krateAction === 'string' && typeof f.actionUrl === 'string' && !(f.$$krateBound && f.$$krateBound.length)) {
      p.action = f.actionUrl;
      if (p.method == null) p.method = 'post';
      p['data-krate-action'] = '';
    }
    if (next) next(v);
  };
}
