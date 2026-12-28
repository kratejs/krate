// krate migrate: next.config redirect helper (begin)
type __KrateCondition = { type: string; key?: string; value?: string };
function __krateConditionsMatch(request: Request, url: URL, has: __KrateCondition[], missing: __KrateCondition[], params: Record<string, string>): boolean {
  const read = (c: __KrateCondition): string | undefined => {
    switch (c.type) {
      case "header":
        return request.headers.get(c.key || "") || undefined;
      case "cookie":
        for (const part of (request.headers.get("cookie") || "").split(";")) {
          const i = part.indexOf("=");
          if (i > 0 && part.slice(0, i).trim() === c.key) {
            const raw = part.slice(i + 1).trim();
            try { return decodeURIComponent(raw) || undefined; } catch { return raw || undefined; }
          }
        }
        return undefined;
      case "query": {
        const all = url.searchParams.getAll(c.key || "");
        return all.length ? all[all.length - 1] || undefined : undefined;
      }
      case "host":
        return (request.headers.get("host") || url.host).split(":")[0].toLowerCase() || undefined;
    }
    return undefined;
  };
  const test = (c: __KrateCondition, into: Record<string, string>): boolean => {
    const value = read(c);
    if (!value) return false;
    if (!c.value) {
      const key = c.type === "header" ? (c.key || "").toLowerCase() : c.key || "";
      into[key.replace(/[^A-Za-z]/g, "")] = value;
      return true;
    }
    const m = new RegExp("^(?:" + c.value + ")$").exec(value);
    if (!m) return false;
    if (m.groups) Object.assign(into, m.groups);
    else if (c.type === "host" && m[0]) into.host = m[0];
    return true;
  };
  for (const c of has) if (!test(c, params)) return false;
  for (const c of missing) if (test(c, {})) return false;
  return true;
}
function __krateNextRedirect(request: Request, rule: { pattern: string; names: string[]; mods: Record<string, string>; destination: string; status: number; has: __KrateCondition[]; missing: __KrateCondition[] }): Response | null {
  const url = new URL(request.url);
  const m = new RegExp(rule.pattern).exec(url.pathname);
  if (!m) return null;
  const params: Record<string, string> = {};
  rule.names.forEach((name, i) => { if (name) params[name] = m[i + 1] === undefined ? "" : m[i + 1]; });
  if (!__krateConditionsMatch(request, url, rule.has, rule.missing, params)) return null;
  const enc = (v: string) => v.split("/").map(encodeURIComponent).join("/");
  let dest = rule.destination;
  if ("splat" in params) {
    if (dest.includes(":splat")) dest = dest.split(":splat").join(enc(params.splat));
    else if (params.splat) dest = dest.replace(/\/+$/, "") + "/" + enc(params.splat);
  }
  dest = dest.replace(/:([A-Za-z_][A-Za-z0-9_]*)([*+?])?/g, (all: string, name: string, mod?: string) => {
    if (name === "splat" || !(name in params)) return all;
    return enc(params[name]) + (mod && rule.mods[name] !== mod ? mod : "");
  });
  if (rule.destination.startsWith("/") && !rule.destination.startsWith("//")) dest = dest.replace(/^[\/\\]{2,}/, "/");
  let frag = "";
  const h = dest.indexOf("#");
  if (h >= 0) { frag = dest.slice(h); dest = dest.slice(0, h); }
  let destQuery = "";
  const q = dest.indexOf("?");
  if (q >= 0) { destQuery = dest.slice(q + 1); dest = dest.slice(0, q); }
  const merged = new URLSearchParams(url.search);
  const fromDest = new URLSearchParams(destQuery);
  for (const key of new Set(fromDest.keys())) {
    merged.delete(key);
    for (const v of fromDest.getAll(key)) merged.append(key, v);
  }
  const qs = merged.toString().replace(/\+/g, "%20");
  return new Response(null, { status: rule.status, headers: { Location: dest + (qs ? "?" + qs : "") + frag } });
}
// krate migrate: next.config redirect helper (end)
