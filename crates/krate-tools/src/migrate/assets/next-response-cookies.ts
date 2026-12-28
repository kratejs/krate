type __KrateCookieOptions = {
  path?: string;
  domain?: string;
  expires?: Date | string | number;
  maxAge?: number;
  httpOnly?: boolean;
  secure?: boolean;
  partitioned?: boolean;
  priority?: string;
  sameSite?: boolean | string;
};

function __krateCookieHeader(name: string, value: string, o: __KrateCookieOptions = {}): string {
  let s = encodeURIComponent(name) + "=" + encodeURIComponent(value);
  s += "; Path=" + (o.path === undefined ? "/" : o.path);
  if (o.domain) s += "; Domain=" + o.domain;
  if (o.expires) s += "; Expires=" + new Date(o.expires).toUTCString();
  if (typeof o.maxAge === "number") s += "; Max-Age=" + Math.floor(o.maxAge);
  if (o.httpOnly) s += "; HttpOnly";
  if (o.secure) s += "; Secure";
  if (o.partitioned) s += "; Partitioned";
  if (o.priority) s += "; Priority=" + o.priority;
  if (o.sameSite) s += "; SameSite=" + (o.sameSite === true ? "Strict" : String(o.sameSite).charAt(0).toUpperCase() + String(o.sameSite).slice(1).toLowerCase());
  return s;
}

type __KrateCookie = { name: string; value: string };
type __KrateResponseCookies = {
  get(name: string): __KrateCookie | undefined;
  getAll(name?: string): __KrateCookie[];
  has(name: string): boolean;
  set(name: string | ({ name: string; value: string } & __KrateCookieOptions), value?: string, opts?: __KrateCookieOptions): __KrateResponseCookies;
  delete(name: string | { name: string; path?: string; domain?: string }): __KrateResponseCookies;
};

function __krateWithCookies<T extends Response>(res: T): T & { readonly cookies: __KrateResponseCookies } {
  const list = (): __KrateCookie[] =>
    res.headers.getSetCookie().map((c) => {
      const first = c.split(";")[0] ?? "";
      const i = first.indexOf("=");
      return { name: decodeURIComponent(first.slice(0, i)), value: decodeURIComponent(first.slice(i + 1)) };
    });
  const cookies: __KrateResponseCookies = {
    get: (name: string) => list().filter((c) => c.name === name).pop(),
    getAll: (name?: string) => list().filter((c) => name === undefined || c.name === name),
    has: (name: string) => list().some((c) => c.name === name),
    set(name, value, opts) {
      if (typeof name === "object") res.headers.append("set-cookie", __krateCookieHeader(name.name, name.value, name));
      else res.headers.append("set-cookie", __krateCookieHeader(name, value ?? "", opts));
      return cookies;
    },
    delete(name) {
      const o: { name: string; path?: string; domain?: string } = typeof name === "object" ? name : { name };
      res.headers.append("set-cookie", __krateCookieHeader(o.name, "", { path: o.path, domain: o.domain, expires: new Date(0), maxAge: 0 }));
      return cookies;
    },
  };
  Object.defineProperty(res, "cookies", { value: cookies, enumerable: false });
  return res as T & { readonly cookies: __KrateResponseCookies };
}

