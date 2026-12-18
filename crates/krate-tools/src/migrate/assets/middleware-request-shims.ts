function __krateCookieJar(request: Request) {
  const values = new Map<string, string>();
  for (const part of (request.headers.get("cookie") || "").split(";")) {
    const i = part.indexOf("=");
    if (i <= 0) continue;
    const name = part.slice(0, i).trim();
    if (!name || values.has(name)) continue;
    let value = part.slice(i + 1).trim();
    if (value.startsWith('"') && value.endsWith('"')) value = value.slice(1, -1);
    try { value = decodeURIComponent(value); } catch { /* keep the raw value */ }
    values.set(name, value);
  }
  return {
    get: (name: string) => values.has(name) ? { name, value: values.get(name) as string } : undefined,
    getAll: () => [...values].map(([name, value]) => ({ name, value })),
    has: (name: string) => values.has(name),
  };
}
function __krateIP(request: Request) {
  return (request.headers.get("x-forwarded-for") || request.headers.get("x-real-ip") || "").split(",")[0]?.trim() ?? "";
}
function __krateGeo(request: Request) {
  const h = request.headers;
  return {
    country: h.get("x-vercel-ip-country") || h.get("cf-ipcountry") || undefined,
    region: h.get("x-vercel-ip-country-region") || undefined,
    city: h.get("x-vercel-ip-city") || undefined,
  };
}

