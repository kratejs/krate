function __krateMatcher(pattern: string, pathname: string): boolean {
  const source = pattern.replace(/\/:[A-Za-z_]\w*(\((?:\\.|[^()\\])*\))?([*+?])?/g, (_m: string, custom?: string, mod?: string) => {
    const seg = custom || "[^/]+";
    if (mod === "*") return "(?:/" + seg + ")*";
    if (mod === "+") return "(?:/" + seg + ")+";
    if (mod === "?") return "(?:/" + seg + ")?";
    return "/" + seg;
  });
  return new RegExp("^" + source + "$").test(pathname);
}
