// Island hosts in tables: an HTML parser moves an element a table cannot hold
// in front of it, so the hosts and slots there are written as comments, which
// the page's code makes elements again before it mounts. The compiler does the
// same for the pages it renders (krate-renderer's table_hosts.rs).

const TABLE = new Set(['table', 'thead', 'tbody', 'tfoot', 'tr', 'colgroup']);
const CELL = new Set(['td', 'th', 'caption']);
const isHost = (name: string): boolean => name.startsWith('krate-');

const ATTRS = `(?:"[^"]*"|'[^']*'|[^"'>])*`;
const TOKEN = new RegExp(
  `<!--[^]*?-->|<(script|style|textarea)\\b[^]*?(?=</\\1)|<(/?)(table|thead|tbody|tfoot|tr|colgroup|td|th|caption|krate-island|krate-children)(?![\\w-])(${ATTRS})>`,
  'g',
);
// The first element in a host is a part of a table: what is around it may
// come later (the content of a slot, or of a streamed boundary).
const HOLDS_PART = new RegExp(
  `(?:\\s+|<!--[^]*?-->|<krate-(?:island|children)(?![\\w-])${ATTRS}>)*<(?:tr|td|th|thead|tbody|tfoot|caption|colgroup|col)(?![\\w-])`,
  'y',
);

/** Whether the end tag of the open element `name` may be left out before `next`. */
function ends(name: string, next: string): boolean {
  if (next === 'td' || next === 'th') return name === 'td' || name === 'th';
  if (next === 'tr') return CELL.has(name) || name === 'tr' || name === 'colgroup';
  if (next === 'thead' || next === 'tbody' || next === 'tfoot') return !isHost(name) && name !== 'table';
  return false;
}

/** `html` with the island hosts and slots in its tables written as comments. */
export function tableHosts(html: string): string {
  if (!html.includes('<krate-') || !/<t(?:able|body|head|foot|r|d|h)\b/.test(html)) return html;
  const open: { name: string; comment: boolean }[] = [];
  return html.replace(TOKEN, (tag: string, _raw: string, close: string, name: string, attrs: string, at: number) => {
    if (!name) return tag;
    if (close) {
      let i = open.length - 1;
      while (i >= 0 && open[i].name !== name) i--;
      if (i < 0) return tag;
      const { comment } = open[i];
      open.length = i;
      return comment ? '<!--/krate-host-->' : tag;
    }
    let comment = false;
    if (isHost(name)) {
      let i = open.length - 1;
      while (i >= 0 && isHost(open[i].name)) i--;
      HOLDS_PART.lastIndex = at + tag.length;
      comment = (i >= 0 && TABLE.has(open[i].name)) || HOLDS_PART.test(html);
    } else {
      while (open.length && ends(open[open.length - 1].name, name)) open.pop();
    }
    open.push({ name, comment });
    return comment ? `<!--krate-host ${name}${attrs.replace(/>/g, '&gt;')}-->` : tag;
  });
}
