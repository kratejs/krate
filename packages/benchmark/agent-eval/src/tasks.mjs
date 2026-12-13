// The 30 tasks. Each has a framework-neutral prompt (what to build, never how),
// optional per-framework seed files for tasks that start from existing code or
// data, and a grader that checks behaviour only, so the same code grades both
// frameworks.
//
// Routes are written once; the page seeds below name the two frameworks' file
// conventions explicitly.
import { makePng, writeFiles } from './util.mjs';
import fs from 'node:fs';
import path from 'node:path';

export async function poll(fn, { timeout = 6000, every = 100 } = {}) {
  const t0 = Date.now();
  let last;
  while (Date.now() - t0 < timeout) {
    try {
      last = await fn();
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await new Promise((r) => setTimeout(r, every));
  }
  throw new Error(`timed out waiting for condition${last instanceof Error ? ` (${last.message.split('\n')[0]})` : ''}`);
}

const heading = (page, text, level = 1) => page.getByRole('heading', { level, name: text, exact: true });
const visible = async (loc) => (await loc.count()) > 0 && (await loc.first().isVisible());
const text = (page, t) => page.getByText(t, { exact: true });
// The numeric readout of the counter on the home page.
const readout = (page) => page.locator('main').getByText(/^-?\d+$/).first();
const btn = (page, name) => page.getByRole('button', { name, exact: true });

// Seed file helpers: one entry per framework.
const K = (route, src) => ({ [`src/pages/${route}.tsx`]: src });
const N = (route, src) => ({ [`src/app/${route}/page.tsx`]: src });

const PRODUCTS = [
  { name: 'Widget', price: 9.99 },
  { name: 'Gadget', price: 24.5 },
  { name: 'Gizmo', price: 4 },
];
const CHANGELOG = '# Changelog\n\n## v1.2\n\n- Added dark mode\n- Fixed login bug\n\n## v1.1\n\n- Initial release\n';

const FLAKY_ROUTE = 'export async function GET() {\n  return Response.json({ error: "boom" }, { status: 500 });\n}\n';
const SLOW_ROUTE = 'export async function GET() {\n  await new Promise((resolve) => setTimeout(resolve, 1500));\n  return Response.json({ value: 42 });\n}\n';
const SUM_ROUTE =
  'export async function GET(request: Request) {\n  const url = new URL(request.url);\n  const a: any = url.searchParams.get("a") ?? "0";\n  const b: any = url.searchParams.get("b") ?? "0";\n  return Response.json({ sum: a + b });\n}\n';

const FEEDBACK = `<section className="hero">
      <h1>Feedback</h1>
      <form>
        <input type="text" name="name" placeholder="Your name" />
        <button type="submit">Send</button>
      </form>
    </section>`;
const GUIDE = `<section className="hero">
      <h1>Guide</h1>
      <h3>Install</h3>
      <p>Run the installer.</p>
      <h3>Usage</h3>
      <p>Call the tool.</p>
      <h5>Options</h5>
      <p>There are none.</p>
    </section>`;
const CART_DATA = 'const items = [\n  { name: "Book", price: "10" },\n  { name: "Lamp", price: "20" },\n  { name: "Pen", price: "5" },\n];\n';
const CART_BODY = `<section className="hero">
      <h1>Cart</h1>
      <ul>
        {items.map((item) => (
          <li key={item.name}>{item.name} - \${item.price}</li>
        ))}
      </ul>
      <p>Total: \${total}</p>
    </section>`;
const CART_TOTAL = 'const total = items.reduce((sum: any, item) => sum + item.price, 0);\n';
const STEPPER_BODY = `<section className="hero">
      <h1>Stepper</h1>
      <p>Count: {count}</p>
      <button type="button" onClick={() => setCount(count - 1)}>-</button>
      <button type="button" onClick={() => setCount(count + 2)}>+</button>
    </section>`;

const wrap = (body, pre = '') => `${pre}export default function Page() {\n  return (\n    ${body}\n  );\n}\n`;

export const tasks = [
  {
    id: 'static-page',
    category: 'pages',
    prompt: 'Add a Contact page at /contact. It has a heading "Contact" and a paragraph containing the email address hello@acme.example. Add a "Contact" link to the site navigation so it appears on every page.',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('/contact heading and email', () => ctx.page('/contact', async (p) => { await heading(p, 'Contact').waitFor(); await p.getByText('hello@acme.example').first().waitFor(); }));
      await c.try('nav link on home navigates', () => ctx.page('/', async (p) => { await p.locator('nav').getByRole('link', { name: 'Contact', exact: true }).click(); await heading(p, 'Contact').waitFor(); }));
      await c.try('nav link on about', () => ctx.page('/about', async (p) => { await p.locator('nav').getByRole('link', { name: 'Contact', exact: true }).waitFor(); }));
    },
  },
  {
    id: 'nested-route',
    category: 'pages',
    prompt: 'Add a Docs section: /docs has a heading "Docs" and a link "Getting Started" that goes to /docs/getting-started, which has a heading "Getting Started".',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('/docs links to the child page', () => ctx.page('/docs', async (p) => { await heading(p, 'Docs').waitFor(); await p.getByRole('link', { name: 'Getting Started', exact: true }).click(); await p.waitForURL(/\/docs\/getting-started\/?$/); await heading(p, 'Getting Started').waitFor(); }));
      await c.try('child page loads directly', async () => { const r = await ctx.get('/docs/getting-started'); return r.status === 200 && /Getting Started/.test(r.text); });
    },
  },
  {
    id: 'dynamic-slugs',
    category: 'routing',
    prompt: 'Add a blog. The only posts are the slugs hello-world, second-post and third-post, shown at /blog/hello-world, /blog/second-post and /blog/third-post with the headings "Hello World", "Second Post" and "Third Post". Those pages must be generated ahead of time from this fixed list. Any other /blog/<something> URL must return the not-found page with status 404.',
    async grade(ctx) {
      const c = ctx.checks;
      for (const [slug, title] of [['hello-world', 'Hello World'], ['second-post', 'Second Post'], ['third-post', 'Third Post']]) {
        await c.try(`/blog/${slug}`, () => ctx.page(`/blog/${slug}`, (p) => heading(p, title).waitFor()));
      }
      const r = await ctx.get('/blog/not-a-post');
      c.ok('unknown slug is 404', r.status === 404, `status ${r.status}`);
    },
  },
  {
    id: 'page-meta',
    category: 'metadata',
    prompt: 'Give the About page the document title "About Acme" and the meta description "Learn what Acme Site is about." Leave the home page title as it is.',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('about title', () => ctx.page('/about', async (p) => (await p.title()) === 'About Acme'));
      await c.try('about description', () => ctx.page('/about', async (p) => (await p.locator('meta[name="description"]').getAttribute('content')) === 'Learn what Acme Site is about.'));
      await c.try('home title unchanged', () => ctx.page('/', async (p) => (await p.title()) === 'Acme Site'));
    },
  },
  {
    id: 'toggle',
    category: 'interactivity',
    prompt: 'On the About page add a button labelled "Toggle details". The paragraph "Secret details" is hidden at first; each click on the button shows it or hides it again.',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('toggle cycle', () => ctx.page('/about', async (p) => {
        const d = text(p, 'Secret details');
        if (await visible(d)) throw new Error('visible before click');
        await btn(p, 'Toggle details').click();
        await poll(() => visible(d), { timeout: 3000 });
        await btn(p, 'Toggle details').click();
        await poll(async () => !(await visible(d)), { timeout: 3000 });
      }));
    },
  },
  {
    id: 'tabs',
    category: 'interactivity',
    prompt: 'Add a page /tabs with three tabs labelled One, Two and Three (use proper tab semantics so assistive tech sees tabs). Tab One is selected at first. The panel shows "Content one", "Content two" or "Content three" for the selected tab and only that one.',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('tab panels switch', () => ctx.page('/tabs', async (p) => {
        const names = ['One', 'Two', 'Three'];
        const content = (n) => text(p, `Content ${n.toLowerCase()}`);
        await poll(() => visible(content('One')), { timeout: 3000 });
        for (const n of names) {
          await p.getByRole('tab', { name: n, exact: true }).click();
          await poll(() => visible(content(n)), { timeout: 3000 });
          for (const o of names.filter((x) => x !== n)) if (await visible(content(o))) throw new Error(`Content ${o} still visible on ${n}`);
        }
      }));
    },
  },
  {
    id: 'form-validation',
    category: 'interactivity',
    prompt: 'Add a page /signup with a field labelled "Email" and a "Sign up" button. If the email does not contain an @, clicking the button shows the text "Invalid email" in the page. If it does, the page shows "Thanks, <the email>" instead. Do this in the browser; do not rely on the browser\'s built-in validation popup.',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('invalid then valid', () => ctx.page('/signup', async (p) => {
        await p.getByLabel('Email').fill('not-an-email');
        await btn(p, 'Sign up').click();
        await text(p, 'Invalid email').waitFor({ timeout: 3000 });
        if ((await p.getByText(/^Thanks,/).count()) > 0) throw new Error('thanks shown for invalid email');
        await p.getByLabel('Email').fill('ann@example.com');
        await btn(p, 'Sign up').click();
        await text(p, 'Thanks, ann@example.com').waitFor({ timeout: 3000 });
        await poll(async () => !(await visible(text(p, 'Invalid email'))), { timeout: 2000 });
      }));
    },
  },
  {
    id: 'api-get',
    category: 'api',
    prompt: 'Add a JSON endpoint: GET /api/hello responds with {"message":"hello"}.',
    async grade(ctx) {
      const r = await ctx.get('/api/hello');
      ctx.checks.ok('status 200', r.status === 200, `status ${r.status}`);
      ctx.checks.ok('json content type', /json/i.test(r.type), r.type);
      ctx.checks.ok('body', r.json && r.json.message === 'hello', r.text.slice(0, 120));
    },
  },
  {
    id: 'api-post',
    category: 'api',
    prompt: 'Add a JSON endpoint POST /api/echo. Given {"name":"Ada"} it responds with {"greeting":"Hello, Ada!"}. If the body has no name it responds with status 400 and a JSON body.',
    async grade(ctx) {
      const c = ctx.checks;
      const ok = await ctx.post('/api/echo', { name: 'Ada' });
      c.ok('greeting', ok.status === 200 && ok.json && ok.json.greeting === 'Hello, Ada!', `${ok.status} ${ok.text.slice(0, 120)}`);
      c.ok('json content type', /json/i.test(ok.type), ok.type);
      const bad = await ctx.post('/api/echo', {});
      c.ok('missing name is 400 JSON', bad.status === 400 && bad.json !== null, `${bad.status} ${bad.text.slice(0, 120)}`);
    },
  },
  {
    id: 'server-form',
    category: 'api',
    prompt: 'Add a page /subscribe with a field labelled "Email" and a "Subscribe" button. Submitting the form sends it to the server with a POST request, and the page then shows "Subscribed: <the email>".',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('submit posts and shows result', async () => {
        let posts = 0;
        await ctx.page('/subscribe', async (p) => {
          await p.getByLabel('Email').fill('ann@example.com');
          await btn(p, 'Subscribe').click();
          await text(p, 'Subscribed: ann@example.com').waitFor({ timeout: 8000 });
        }, { pre: (p) => p.on('request', (r) => { if (r.method() === 'POST') posts++; }) });
        if (posts === 0) throw new Error('no POST request was sent');
      });
    },
  },
  {
    id: 'data-json',
    category: 'data',
    prompt: 'The file data/products.json lists products with a name and a price. Add a page /products that lists every product with its name and its price formatted with two decimals and a dollar sign, like $9.99. The page must reflect the file when the app is rebuilt.',
    seed: () => ({ both: { 'data/products.json': JSON.stringify(PRODUCTS, null, 2) + '\n' } }),
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('lists the products', () => ctx.page('/products', async (p) => {
        for (const t of ['Widget', '$9.99', 'Gadget', '$24.50', 'Gizmo', '$4.00']) await p.getByText(t).first().waitFor({ timeout: 3000 });
      }));
      await c.try('follows the data file after a rebuild', async () => {
        await ctx.restart({ mutate: (dir) => fs.writeFileSync(path.join(dir, 'data/products.json'), JSON.stringify([{ name: 'Sprocket', price: 5 }, { name: 'Gadget', price: 24.5 }])) });
        await ctx.page('/products', async (p) => {
          await p.getByText('Sprocket').first().waitFor({ timeout: 3000 });
          await p.getByText('$5.00').first().waitFor({ timeout: 3000 });
          if ((await p.getByText('Widget').count()) > 0) throw new Error('old product still shown');
        });
      });
    },
  },
  {
    id: 'data-markdown',
    category: 'data',
    prompt: 'The file data/changelog.md is a Markdown document. Add a page /changelog that shows it as formatted content (headings and bullet lists, not raw Markdown).',
    seed: () => ({ both: { 'data/changelog.md': CHANGELOG } }),
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('rendered markdown', () => ctx.page('/changelog', async (p) => {
        await heading(p, 'Changelog').waitFor();
        await heading(p, 'v1.2', 2).waitFor();
        await heading(p, 'v1.1', 2).waitFor();
        for (const t of ['Added dark mode', 'Fixed login bug', 'Initial release']) await p.getByRole('listitem').filter({ hasText: t }).first().waitFor({ timeout: 3000 });
        const body = await p.locator('main').textContent();
        if (/^#{1,3} /m.test(body) || /^- /m.test(body)) throw new Error('raw markdown syntax visible');
      }));
    },
  },
  {
    id: 'redirect',
    category: 'routing',
    prompt: 'Add a Pricing page at /pricing with the heading "Pricing". Make /old-pricing permanently redirect to /pricing.',
    async grade(ctx) {
      const c = ctx.checks;
      const r = await ctx.get('/old-pricing', { redirect: 'manual' });
      c.ok('permanent redirect status', r.status === 301 || r.status === 308, `status ${r.status}`);
      c.ok('redirect target', /\/pricing\/?$/.test(r.location), `location ${r.location}`);
      await c.try('/pricing heading', () => ctx.page('/pricing', (p) => heading(p, 'Pricing').waitFor()));
      await c.try('browser follows the redirect', () => ctx.page('/old-pricing', async (p) => { await heading(p, 'Pricing').waitFor(); }));
    },
  },
  {
    id: 'custom-404',
    category: 'routing',
    prompt: 'Customise the not-found page: any URL that does not exist shows the heading "Lost in space" and still returns status 404.',
    async grade(ctx) {
      const c = ctx.checks;
      const r = await ctx.get('/definitely/not/here');
      c.ok('status 404', r.status === 404, `status ${r.status}`);
      await c.try('heading', () => ctx.page('/definitely/not/here', (p) => heading(p, 'Lost in space').waitFor()));
      const a = await ctx.get('/about');
      c.ok('about still 200', a.status === 200, `status ${a.status}`);
    },
  },
  {
    id: 'image-alt',
    category: 'content',
    prompt: 'The file public/team.png is a team photo. Show it on the About page as an image with the alt text "The Acme team".',
    seed: () => ({ binary: { 'public/team.png': makePng(120, 80) } }),
    async grade(ctx) {
      await ctx.checks.try('image with alt loads', () => ctx.page('/about', async (p) => {
        const img = p.getByRole('img', { name: 'The Acme team', exact: true });
        await img.waitFor();
        await poll(() => img.evaluate((e) => e.complete && e.naturalWidth > 0), { timeout: 5000 });
      }));
    },
  },
  {
    id: 'layout-footer',
    category: 'layout',
    prompt: 'Add the line "Questions? support@acme.example" to the footer of the shared site layout, so it appears on every page.',
    async grade(ctx) {
      const c = ctx.checks;
      for (const p of ['/', '/about']) await c.try(`footer on ${p}`, () => ctx.page(p, (pg) => pg.locator('footer').getByText('Questions? support@acme.example').waitFor()));
    },
  },
  {
    id: 'shared-component',
    category: 'layout',
    prompt: 'Create one reusable callout component and use it on both the home page and the About page. It takes a message and is marked up as a note (ARIA role "note"). The home page shows the message "Welcome back"; the About page shows "Learn about us".',
    async grade(ctx) {
      const c = ctx.checks;
      for (const [p, msg] of [['/', 'Welcome back'], ['/about', 'Learn about us']]) {
        await c.try(`note on ${p}`, () => ctx.page(p, async (pg) => {
          const n = pg.getByRole('note');
          await n.filter({ hasText: msg }).first().waitFor();
          if ((await n.count()) !== 1) throw new Error(`expected 1 note, found ${await n.count()}`);
        }));
      }
    },
  },
  {
    id: 'loading-state',
    category: 'states',
    prompt: 'GET /api/slow already exists; it answers after about 1.5 seconds with {"value":42}. Add a page /slow that shows "Loading..." while waiting for it and then "Value: 42" instead.',
    seed: () => ({ krate: { 'src/api/slow.ts': SLOW_ROUTE }, next: { 'src/app/api/slow/route.ts': SLOW_ROUTE } }),
    async grade(ctx) {
      await ctx.checks.try('loading then value', () => ctx.page('/slow', async (p) => {
        await text(p, 'Loading...').waitFor({ timeout: 1200 });
        await text(p, 'Value: 42').waitFor({ timeout: 9000 });
        if (await visible(text(p, 'Loading...'))) throw new Error('Loading... still visible after the value arrived');
      }, { settle: false }));
    },
  },
  {
    id: 'error-state',
    category: 'states',
    prompt: 'GET /api/flaky already exists and always fails with status 500. Add a page /flaky that requests it from the browser. When the request fails the page shows "Something went wrong" and a "Retry" button; clicking Retry requests the endpoint again.',
    seed: () => ({ krate: { 'src/api/flaky.ts': FLAKY_ROUTE }, next: { 'src/app/api/flaky/route.ts': FLAKY_ROUTE } }),
    async grade(ctx) {
      await ctx.checks.try('error shown and retry refetches', async () => {
        let hits = 0;
        await ctx.page('/flaky', async (p) => {
          await text(p, 'Something went wrong').waitFor({ timeout: 6000 });
          const before = hits;
          if (before < 1) throw new Error('the page never requested /api/flaky');
          await btn(p, 'Retry').click();
          await poll(() => hits > before, { timeout: 4000 });
          await text(p, 'Something went wrong').waitFor({ timeout: 4000 });
        }, { pre: (p) => p.on('request', (r) => { if (/\/api\/flaky(\?|$)/.test(r.url())) hits++; }) });
      });
    },
  },
  {
    id: 'env-var',
    category: 'config',
    prompt: 'Add a page /greeting that shows "Greeting: <value>", where value is the environment variable GREETING. If GREETING is not set it shows "Greeting: Hello". The app is built and started with the same environment.',
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('default when unset', () => ctx.page('/greeting', (p) => text(p, 'Greeting: Hello').waitFor({ timeout: 3000 })));
      await c.try('uses GREETING when set', async () => {
        await ctx.restart({ env: { GREETING: 'Howdy123' } });
        await ctx.page('/greeting', (p) => text(p, 'Greeting: Howdy123').waitFor({ timeout: 3000 }));
      });
    },
  },
  {
    id: 'a11y-label',
    category: 'accessibility',
    prompt: 'The name field on the /feedback page has no accessible label, so screen readers cannot say what it is for. Fix it so the field is labelled "Your name". Keep the field and the Send button working as they are.',
    seed: () => ({ krate: K('feedback', wrap(FEEDBACK)), next: N('feedback', wrap(FEEDBACK)) }),
    async grade(ctx) {
      const c = ctx.checks;
      await c.try('field has accessible name', () => ctx.page('/feedback', async (p) => {
        const f = p.getByLabel('Your name', { exact: true });
        await f.waitFor();
        if ((await f.count()) !== 1) throw new Error(`labelled elements: ${await f.count()}`);
        if ((await f.evaluate((e) => e.tagName)) !== 'INPUT') throw new Error('label is not on the input');
        await btn(p, 'Send').waitFor();
      }));
    },
  },
  {
    id: 'a11y-headings',
    category: 'accessibility',
    prompt: 'The /guide page skips heading levels (screen reader users navigate by headings). Fix the heading structure so levels never skip: one h1, and no heading more than one level deeper than the one before it. Keep every heading text and the order.',
    seed: () => ({ krate: K('guide', wrap(GUIDE)), next: N('guide', wrap(GUIDE)) }),
    async grade(ctx) {
      await ctx.checks.try('valid outline', () => ctx.page('/guide', async (p) => {
        const hs = await p.locator('h1,h2,h3,h4,h5,h6').evaluateAll((els) => els.map((e) => ({ level: Number(e.tagName[1]), text: e.textContent.trim() })));
        const texts = hs.map((h) => h.text);
        if (JSON.stringify(texts) !== JSON.stringify(['Guide', 'Install', 'Usage', 'Options'])) throw new Error(`headings: ${texts.join('|')}`);
        if (hs[0].level !== 1 || hs.filter((h) => h.level === 1).length !== 1) throw new Error('need exactly one h1 first');
        for (let i = 1; i < hs.length; i++) if (hs[i].level > hs[i - 1].level + 1) throw new Error(`h${hs[i - 1].level} then h${hs[i].level}`);
      }));
    },
  },
  {
    id: 'bug-stepper',
    category: 'bugfix',
    prompt: 'On /stepper the "+" button increases the count by 2 instead of 1. Fix the bug. The "-" button must keep decreasing by 1.',
    seed: () => ({
      krate: K('stepper', wrap(STEPPER_BODY, 'import { useState } from "react";\n\n').replace('export default function Page() {', 'export default function Page() {\n  const [count, setCount] = useState(0);')),
      next: N('stepper', wrap(STEPPER_BODY, '"use client";\n\nimport { useState } from "react";\n\n').replace('export default function Page() {', 'export default function Page() {\n  const [count, setCount] = useState(0);')),
    }),
    async grade(ctx) {
      await ctx.checks.try('plus and minus step by one', () => ctx.page('/stepper', async (p) => {
        await btn(p, '+').click();
        await btn(p, '+').click();
        await text(p, 'Count: 2').waitFor({ timeout: 3000 });
        await btn(p, '-').click();
        await text(p, 'Count: 1').waitFor({ timeout: 3000 });
      }));
    },
  },
  {
    id: 'bug-cart',
    category: 'bugfix',
    prompt: 'The total on /cart is wrong. For the three items listed it must read exactly "Total: $35.00". Fix the bug and keep the item list.',
    seed: () => ({
      krate: K('cart', wrap(CART_BODY, CART_DATA + '\n').replace('export default function Page() {', `export default function Page() {\n  ${CART_TOTAL}`)),
      next: N('cart', wrap(CART_BODY, CART_DATA + '\n').replace('export default function Page() {', `export default function Page() {\n  ${CART_TOTAL}`)),
    }),
    async grade(ctx) {
      await ctx.checks.try('total and list', () => ctx.page('/cart', async (p) => {
        await text(p, 'Total: $35.00').waitFor({ timeout: 3000 });
        for (const t of ['Book - $10', 'Lamp - $20', 'Pen - $5']) await text(p, t).waitFor({ timeout: 2000 });
      }));
    },
  },
  {
    id: 'bug-api-sum',
    category: 'bugfix',
    prompt: 'GET /api/sum?a=2&b=3 should respond with {"sum":5} but it responds with {"sum":"23"}. Fix the bug so the sum is a number, including for decimals.',
    seed: () => ({ krate: { 'src/api/sum.ts': SUM_ROUTE }, next: { 'src/app/api/sum/route.ts': SUM_ROUTE } }),
    async grade(ctx) {
      const c = ctx.checks;
      for (const [q, want] of [['a=2&b=3', 5], ['a=10&b=15', 25], ['a=1.5&b=2', 3.5]]) {
        const r = await ctx.get(`/api/sum?${q}`);
        c.ok(`sum ${q}`, r.json && r.json.sum === want, `${r.status} ${r.text.slice(0, 100)}`);
      }
    },
  },
  {
    id: 'counter-double',
    category: 'interactivity',
    prompt: 'Add a "Double" button next to the counter on the home page. Clicking it doubles the displayed number. The existing buttons keep working.',
    async grade(ctx) {
      await ctx.checks.try('double after increments', () => ctx.page('/', async (p) => {
        for (let i = 0; i < 3; i++) await btn(p, '+').click();
        await poll(async () => ((await readout(p).textContent()) || '').trim() === '3', { timeout: 3000 });
        await btn(p, 'Double').click();
        await poll(async () => ((await readout(p).textContent()) || '').trim() === '6', { timeout: 3000 });
        await btn(p, 'Reset').click();
        await poll(async () => ((await readout(p).textContent()) || '').trim() === '0', { timeout: 3000 });
      }));
    },
  },
  {
    id: 'counter-persist',
    category: 'interactivity',
    prompt: 'Make the counter on the home page remember its value in the browser, so after a page reload it shows the number it had before.',
    async grade(ctx) {
      await ctx.checks.try('value survives reload', () => ctx.page('/', async (p) => {
        await btn(p, '+').click();
        await btn(p, '+').click();
        await poll(async () => ((await readout(p).textContent()) || '').trim() === '2', { timeout: 3000 });
        await p.reload({ waitUntil: 'networkidle' });
        await poll(async () => ((await readout(p).textContent()) || '').trim() === '2', { timeout: 5000 });
        await btn(p, '+').click();
        await poll(async () => ((await readout(p).textContent()) || '').trim() === '3', { timeout: 3000 });
      }));
    },
  },
  {
    id: 'nav-active',
    category: 'layout',
    prompt: 'In the site navigation, mark the link of the current page as the current page for assistive tech (ARIA current="page"), and no other link. It must stay correct when the visitor navigates between pages through the links.',
    async grade(ctx) {
      const c = ctx.checks;
      const cur = (p) => p.locator('nav a[aria-current="page"]');
      await c.try('home is current', () => ctx.page('/', async (p) => { await poll(async () => (await cur(p).count()) === 1 && ((await cur(p).textContent()) || '').trim() === 'Home', { timeout: 3000 }); }));
      await c.try('about is current when loaded directly', () => ctx.page('/about', async (p) => { await poll(async () => (await cur(p).count()) === 1 && ((await cur(p).textContent()) || '').trim() === 'About', { timeout: 3000 }); }));
      await c.try('updates after clicking a link', () => ctx.page('/', async (p) => {
        await p.locator('nav').getByRole('link', { name: 'About', exact: true }).click();
        await poll(async () => (await cur(p).count()) === 1 && ((await cur(p).textContent()) || '').trim() === 'About', { timeout: 4000 });
      }));
    },
  },
  {
    id: 'list-filter',
    category: 'interactivity',
    prompt: 'Add a page /fruits that lists Apple, Banana, Cherry, Grape, Mango, Papaya, Pineapple and Strawberry as a list, with a text field labelled "Filter". Typing in the field narrows the list to the fruits whose name contains the text, ignoring case. Clearing the field shows all of them again.',
    async grade(ctx) {
      await ctx.checks.try('filtering', () => ctx.page('/fruits', async (p) => {
        const items = () => p.locator('main').getByRole('listitem');
        await poll(async () => (await items().count()) === 8, { timeout: 3000 });
        await p.getByLabel('Filter').fill('AP');
        await poll(async () => JSON.stringify((await items().allInnerTexts()).map((s) => s.trim()).sort()) === JSON.stringify(['Apple', 'Grape', 'Papaya', 'Pineapple']), { timeout: 3000 });
        await p.getByLabel('Filter').fill('');
        await poll(async () => (await items().count()) === 8, { timeout: 3000 });
      }));
    },
  },
  {
    id: 'sitemap',
    category: 'content',
    prompt: 'Serve a sitemap at /sitemap.xml: an XML urlset listing the pages / and /about, written as absolute URLs on https://acme.example (for example https://acme.example/about).',
    async grade(ctx) {
      const c = ctx.checks;
      const r = await ctx.get('/sitemap.xml');
      c.ok('status 200', r.status === 200, `status ${r.status}`);
      c.ok('xml content type', /xml/i.test(r.type), r.type);
      c.ok('urlset', /<urlset[\s>]/.test(r.text), r.text.slice(0, 80));
      c.ok('home url', /<loc>\s*https:\/\/acme\.example\/?\s*<\/loc>/.test(r.text), 'no home <loc>');
      c.ok('about url', /<loc>\s*https:\/\/acme\.example\/about\/?\s*<\/loc>/.test(r.text), 'no about <loc>');
    },
  },
];

// Files to write into a run's app dir before the agent starts.
export function seedFiles(task, fw) {
  const s = task.seed ? task.seed() : {};
  return { text: { ...s.both, ...s[fw] }, binary: s.binary || {} };
}

export function applySeed(task, fw, dir) {
  const { text: t, binary } = seedFiles(task, fw);
  writeFiles(dir, t);
  for (const [rel, buf] of Object.entries(binary)) {
    const p = path.join(dir, rel);
    fs.mkdirSync(path.dirname(p), { recursive: true });
    fs.writeFileSync(p, buf);
  }
}

export const taskIds = tasks.map((t) => t.id);
