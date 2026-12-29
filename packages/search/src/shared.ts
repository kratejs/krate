export interface Destination {
  title: string;
  href: string;
  excerpt?: string;
  section?: string;
  keywords?: string[];
}
export function local(path: unknown): path is string {
  if (
    typeof path !== 'string' ||
    path.length > 2048 ||
    !path.startsWith('/') ||
    path.startsWith('//') ||
    path.includes('\\') ||
    path.trim() !== path
  )
    return false;
  for (const c of path) if (c.charCodeAt(0) < 32) return false;
  return true;
}
export function display(row: Destination): Destination[] {
  if (!row || !local(row.href) || typeof row.title !== 'string' || !row.title.trim()) return [];
  const result: Destination = { href: row.href, title: row.title.slice(0, 200) };
  if (typeof row.excerpt === 'string') result.excerpt = row.excerpt.slice(0, 400);
  if (typeof row.section === 'string') result.section = row.section.slice(0, 200);
  return [result];
}
export function normalize(value: string) {
  return value
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    .toLowerCase()
    .replace(/[_./\s-]+/g, ' ')
    .trim();
}
function near(a: string, b: string) {
  if (a.length < 5 || Math.abs(a.length - b.length) > 1) return false;
  let i = 0;
  while (i < a.length && a[i] === b[i]) i++;
  if (a.length !== b.length)
    return a.slice(i + Number(a.length > b.length)) === b.slice(i + Number(b.length > a.length));
  return (
    a.slice(i + 1) === b.slice(i + 1) ||
    (a[i] === b[i + 1] && a[i + 1] === b[i] && a.slice(i + 2) === b.slice(i + 2))
  );
}
export function prepare(row: Destination, body = '') {
  const title = normalize(row.title),
    heading = normalize(row.section || ''),
    aliases = normalize((row.keywords || []).join(' '));
  return {
    title,
    heading,
    aliases,
    body: normalize(body),
    words: (title + ' ' + heading + ' ' + aliases).split(' '),
  };
}
export function rank(text: string, synonyms: Record<string, string[]> = {}) {
  const q = normalize(text),
    tokens = q
      .split(' ')
      .map((word) => [
        word,
        ...(Object.prototype.hasOwnProperty.call(synonyms, word) ? synonyms[word].map(normalize) : []),
      ]);
  return (entry: ReturnType<typeof prepare>) => {
    if (!q) return 0;
    if (entry.title === q && !entry.heading) return 10000;
    if (entry.heading === q) return 9000;
    let score = 0;
    for (const alternatives of tokens) {
      let best = 0;
      for (const term of alternatives) {
        const value = entry.heading.includes(term)
          ? 80
          : entry.title.includes(term)
            ? entry.heading
              ? 20
              : 70
            : entry.aliases.includes(term)
              ? 50
              : entry.body.includes(term)
                ? 10
                : entry.words.some((w) => near(term, w))
                  ? 6
                  : 0;
        best = Math.max(best, value * (term === alternatives[0] ? 1 : 0.8));
      }
      if (!best) return 0;
      score += best;
    }
    return score;
  };
}
