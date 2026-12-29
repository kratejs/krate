export async function onRequest(context) {
  const url = new URL(context.request.url);
  if (url.hostname === 'krate.js.org') {
    return context.env.ASSETS.fetch(new URL('/legacy', url));
  }
  return context.next();
}
