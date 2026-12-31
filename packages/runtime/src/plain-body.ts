// The text of a response the handler finished. The node server sends it in one
// write, with its length, instead of reading it back through the body stream.
const texts = new WeakMap<Response, string>();

/** A response with this text as its body. */
export function textBody(text: string, init: ResponseInit): Response {
  const res = new Response(text, init);
  texts.set(res, text);
  return res;
}

/** The whole body of `res` when it is known and unread. */
export function plainBody(res: Response): string | undefined {
  return res.bodyUsed ? undefined : texts.get(res);
}
