const name = (e) => (e && e.error && e.error.message) || String(e && (e.reason ?? e.message));
window.addEventListener('error', (e) => console.log('first', e.type, e instanceof ErrorEvent, e.message, name(e), e.cancelable));
window.onerror = function (message, source, line, column, error) {
  console.log('onerror', this === window, message, error && error.message, typeof source, typeof line);
  return error && error.message === 'quiet';
};
window.addEventListener('error', (e) => console.log('last', name(e), e.defaultPrevented));
reportError(new Error('reported'));
reportError(new TypeError('quiet'));
reportError('text');

const target = new EventTarget();
target.addEventListener('go', () => { throw new RangeError('in a listener'); });
target.addEventListener('go', () => console.log('the next listener runs'));
target.dispatchEvent(new Event('go'));
console.log('after dispatch');

setTimeout(() => { throw new Error('in a timer'); }, 10);
queueMicrotask(() => { throw new Error('in a microtask'); });

window.addEventListener('unhandledrejection', (e) => {
  console.log('unhandled', e instanceof PromiseRejectionEvent, e.cancelable, e.reason.message);
  if (e.reason.message === 'handled here') e.preventDefault();
});
window.onunhandledrejection = (e) => {
  console.log('onunhandled', e.reason.message, e.defaultPrevented);
  if (e.reason.message === 'false') return false;
};
Promise.reject(new Error('handled here'));
Promise.reject(new Error('nobody'));
Promise.reject(new Error('false'));
Promise.reject(new Error('caught')).catch(() => console.log('caught'));

setTimeout(() => {
  window.onerror = null;
  reportError(new Error('without onerror'));
  window.addEventListener('error', () => { throw new Error('from the error listener'); });
  reportError(new Error('once'));
  const made = new ErrorEvent('custom', { message: 'm', lineno: 3 });
  const other = new PromiseRejectionEvent('x', { promise: null, reason: 4 });
  console.log(made.message, made.lineno, made.filename === '', made.error, other.reason, window.onerror);
  throw new Error('last');
}, 20);
