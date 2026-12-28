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
}

