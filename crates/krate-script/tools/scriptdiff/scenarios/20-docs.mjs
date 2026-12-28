// The docs site: its chrome and navigation between pages.
export default [
  { name: 'docs: load the index', site: 'web', page: 'docs/index.html', steps: [] },
  { name: 'docs: load a guide', site: 'web', page: 'docs/getting-started/index.html', steps: [] },
  {
    name: 'docs: theme toggle',
    site: 'web',
    page: 'docs/index.html',
    steps: [['click', '#theme-toggle'], ['eval', '[document.documentElement.dataset.theme, localStorage.getItem("krate-theme")]'], ['click', '#theme-toggle']],
  },
  {
    name: 'docs: sidebar sections collapse',
    site: 'web',
    page: 'docs/index.html',
    steps: [['click', 'button[aria-label="Toggle Concepts"]'], ['click', 'button[aria-label="Toggle Guides"]'], ['click', 'button[aria-label="Toggle Concepts"]']],
  },
  {
    name: 'docs: search field',
    site: 'web',
    page: 'docs/index.html',
    steps: [['click', 'button[aria-label="Search documentation"]'], ['type', 'rout'], ['idle'], ['key', 'ArrowDown'], ['key', 'Escape']],
  },
  {
    name: 'docs: table of contents link',
    site: 'web',
    page: 'docs/getting-started/index.html',
    steps: [['click', 'nav.toc-nav a:nth-of-type(3)'], ['idle'], ['scroll', 0, 0], ['idle']],
  },
  {
    name: 'docs: copy a code block',
    site: 'web',
    page: 'docs/getting-started/index.html',
    steps: [['click', 'button[aria-label="Copy code"]'], ['idle']],
  },
  {
    name: 'docs: navigation between pages',
    site: 'web',
    page: 'docs/index.html',
    steps: [['link', 'a[href="/docs/getting-started/"]'], ['link', 'a[href="/docs/core-concepts/routing/"]'], ['back'], ['back'], ['forward']],
  },
];
