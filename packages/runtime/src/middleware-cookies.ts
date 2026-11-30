// Next's x-middleware-set-cookie protocol: NextResponse.next() lists the
// cookies middleware set (Set-Cookie lines joined with commas), and the server
// applies them to the request it forwards so cookies() sees them.

/** Splits comma-joined Set-Cookie lines; the comma in an Expires date stays inside its cookie. */
export function splitSetCookieList(s: string): string[] {
  const out: string[] = [];
  let start = 0;
  for (let i = 0; i < s.length; i++) {
    if (s[i] !== ",") continue;
    let j = i + 1;
    while (j < s.length && (s[j] === " " || s[j] === "\t")) j++;
    let k = j;
    while (k < s.length && s[k] !== "=" && s[k] !== ";" && s[k] !== "," && s[k] !== " ") k++;
    if (k > j && s[k] === "=") {
      const part = s.slice(start, i).trim();
      if (part) out.push(part);
      start = j;
      i = j - 1;
    }
  }
  const last = s.slice(start).trim();
  if (last) out.push(last);
  return out;
}

/** The request Cookie header after applying Set-Cookie lines: set replaces, expired removes. */
export function mergeCookieHeader(cookie: string, lines: string[], now = Date.now()): string {
  const jar = new Map<string, string>();
  for (const part of cookie.split(";")) {
    const p = part.trim();
    if (!p) continue;
    const eq = p.indexOf("=");
    jar.set(eq === -1 ? p : p.slice(0, eq).trim(), eq === -1 ? "" : p.slice(eq + 1));
  }
  for (const value of lines) {
    for (const line of splitSetCookieList(value)) {
      const attrs = line.split(";");
      const first = attrs.shift()!.trim();
      const eq = first.indexOf("=");
      if (eq <= 0) continue;
      const name = first.slice(0, eq).trim();
      let expired = false;
      for (const a of attrs) {
        const i = a.indexOf("=");
        const key = (i === -1 ? a : a.slice(0, i)).trim().toLowerCase();
        const val = i === -1 ? "" : a.slice(i + 1).trim();
        if (key === "max-age" && Number(val) <= 0) expired = true;
        if (key === "expires") {
          const t = Date.parse(val);
          if (!Number.isNaN(t) && t <= now) expired = true;
        }
      }
      jar.delete(name);
      if (!expired) jar.set(name, first.slice(eq + 1).trim());
    }
  }
  return Array.from(jar, ([k, v]) => `${k}=${v}`).join("; ");
}
