type __KrateContinueInit = ResponseInit & { request?: { headers?: HeadersInit } };

function __krateContinue(key: string, value: string, init?: __KrateContinueInit): NextResponse {
  const headers = new Headers(init && init.headers);
  headers.set(key, value);
  const reqHeaders = init && init.request && init.request.headers;
  if (reqHeaders) {
    const names: string[] = [];
    new Headers(reqHeaders).forEach((v: string, k: string) => {
      names.push(k);
      headers.set("x-middleware-request-" + k, v);
    });
    headers.set("x-middleware-override-headers", names.join(","));
  }
  return new NextResponse(null, { headers });
}

class NextResponse extends Response {
  declare readonly cookies: __KrateResponseCookies;
  constructor(body?: BodyInit | null, init?: ResponseInit) {
    super(body, init);
    __krateWithCookies(this);
  }
  static redirect(url: string | URL, init?: number | ResponseInit): NextResponse {
    const opts: ResponseInit = typeof init === "number" ? { status: init } : init || {};
    const headers = new Headers(opts.headers);
    headers.set("location", String(url));
    return new NextResponse(null, { ...opts, status: opts.status || 307, headers });
  }
  static json(body: unknown, init?: ResponseInit): NextResponse {
    const headers = new Headers(init && init.headers);
    if (!headers.has("content-type")) headers.set("content-type", "application/json");
    return new NextResponse(JSON.stringify(body), { ...init, headers });
  }
  static next(init?: __KrateContinueInit): NextResponse {
    return __krateContinue("x-middleware-next", "1", init);
  }
  static rewrite(url: string | URL, init?: __KrateContinueInit): NextResponse {
    return __krateContinue("x-middleware-rewrite", String(url), init);
  }
}

