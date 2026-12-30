// Runs in the project's Node process. Only this fixed probe runs in the app.
// The Rust launcher supplies input before the worker script.
const { origin, request: req, fixture } = input;
const engine = req.engine || 'chromium';
const metrics = {
  launches: 0,
  navigations: 0,
  replays: 0,
  scans: 0,
  screenshots: 0,
  imageBytes: 0,
  blocked: 0,
};
const frames = [];
const send = (result) => console.log('KRATE_RESULT ' + JSON.stringify(result));
const fail = (reason) => {
  throw Object.assign(new Error(), { reason });
};
const timeout = 12000;
const normalized = (path) => path.replace(/\/+$/, '') || '/';

async function measure({ rules, profile, strict, selector, discover, priorTargets }) {
  const root = document.scrollingElement;
  if (
    !root ||
    !document.body ||
    document.querySelector('[data-krate-error], [data-krate-not-found]') ||
    /^(404|not found|page not found|internal server error)\b/i.test(document.title)
  )
    return { reason: 'Error or missing page', issues: [] };
  const rect = (el) => {
    const { x, y, width, height } = el.getBoundingClientRect();
    return { x, y, width, height };
  };
  const one = (s) => {
    if (typeof s !== 'string' || !s.length || s.length > 512) return null;
    const matches = document.querySelectorAll(s);
    return matches.length === 1 && matches[0].getClientRects().length ? matches[0] : null;
  };
  const locator = (el) => {
    const parts = [];
    for (let n = el; n && parts.length < 10; n = n.parentElement) {
      if (n.id && n.id.length < 64 && document.querySelectorAll('#' + CSS.escape(n.id)).length === 1) {
        parts.unshift('#' + CSS.escape(n.id));
        break;
      }
      let pos = 1;
      for (let p = n.previousElementSibling; p; p = p.previousElementSibling) pos++;
      parts.unshift(n.localName + ':nth-child(' + pos + ')');
    }
    return parts.join(' > ');
  };
  const vertical = /vertical|sideways/.test(getComputedStyle(root).writingMode);
  const x = vertical ? 'y' : 'x',
    w = vertical ? 'height' : 'width';
  const client = vertical ? root.clientHeight : root.clientWidth;
  const extent = () => (vertical ? root.scrollHeight : root.scrollWidth);
  const pos = () => (vertical ? scrollY : scrollX);
  const start = pos();
  const move = (n) => window.scrollTo({ [vertical ? 'top' : 'left']: n, behavior: 'instant' });
  const issues = [],
    review = [],
    conditions = [],
    containers = [];
  const out = {
    issues,
    missingPriorTarget: priorTargets?.some((target) => !one(target)),
    review,
    client,
    extent: extent(),
    writingMode: getComputedStyle(root).writingMode,
    dpr: devicePixelRatio,
    fonts: [...document.fonts]
      .filter((f) => f.status === 'loaded')
      .map((f) => f.family.slice(0, 60))
      .slice(0, 24),
    input: navigator.maxTouchPoints ? 'touch' : 'mouse',
    scroll: [scrollX, scrollY],
  };
  const property = vertical ? 'overflowY' : 'overflowX';
  const overflow = getComputedStyle(root)[property];
  const viewportOverflow = overflow === 'visible' ? getComputedStyle(document.body)[property] : overflow;
  if (out.extent - client > 1 && !['hidden', 'clip'].includes(viewportOverflow)) {
    let a, b;
    try {
      move(-out.extent);
      a = pos();
      move(out.extent);
      b = pos();
    } finally {
      move(start);
    }
    if (Math.abs(b - a) > 1) {
      const backwards = a < 0;
      let culprit = root,
        furthest = 0;
      const nodes = document.body.getElementsByTagName('*');
      out.scanned = Math.min(nodes.length, 12000);
      out.truncated = nodes.length > out.scanned;
      for (let i = 0; i < out.scanned; i++) {
        const el = nodes[i],
          r = rect(el);
        const excess = backwards ? -r[x] - start : r[x] + r[w] + start - client;
        if (!r[w] || excess <= furthest || excess > Math.abs(b - a) + 1) continue;
        let clipped = false;
        for (let p = el.parentElement; p && p !== root; p = p.parentElement) {
          if (getComputedStyle(p)[vertical ? 'overflowY' : 'overflowX'] !== 'visible') {
            clipped = true;
            break;
          }
        }
        if (!clipped && getComputedStyle(el).position !== 'fixed') {
          culprit = el;
          furthest = excess;
        }
      }
      issues.push({
        check: 'overflow',
        target: locator(culprit),
        axis: vertical ? 'y' : 'x',
        direction: backwards ? -1 : 1,
        offset: Math.abs(b - a),
        extent: out.extent,
        client,
        rect: rect(culprit),
        sourceConfidence: 'locator',
        role: culprit.localName,
      });
    }
  }
  for (const rule of rules) {
    const { target, relativeTo, check, axis = 'inline', box = 'content', tolerancePx = 1 } = rule;
    const el = one(target),
      ref = one(relativeTo);
    if (
      check !== 'center' ||
      !['inline', 'block', 'x', 'y'].includes(axis) ||
      !['content', 'border'].includes(box) ||
      !Number.isFinite(tolerancePx) ||
      tolerancePx < 0
    ) {
      out.reason = 'Invalid centring contract';
      continue;
    }
    if (
      !el ||
      !ref ||
      getComputedStyle(el).visibility !== 'visible' ||
      getComputedStyle(ref).visibility !== 'visible'
    ) {
      out.reason = 'Contract selector missing, hidden or ambiguous';
      continue;
    }
    const style = getComputedStyle(ref),
      isVertical = /vertical|sideways/.test(style.writingMode);
    const horizontal = axis === 'x' || (axis === 'inline' && !isVertical) || (axis === 'block' && isVertical);
    const [key, size, l, r] = horizontal ? ['x', 'width', 'Left', 'Right'] : ['y', 'height', 'Top', 'Bottom'];
    const inset = (side) =>
      box === 'border'
        ? 0
        : parseFloat(style['padding' + side]) + parseFloat(style['border' + side + 'Width']);
    const ar = rect(el),
      br = rect(ref);
    if (!ar[size] || !br[size] || ref.getClientRects().length !== 1 || el.getClientRects().length !== 1) {
      out.reason = 'Ambiguous reference or target geometry';
      continue;
    }
    if (box === 'content') {
      for (let node = ref; node; node = node.parentElement) {
        const css = getComputedStyle(node);
        if (
          css.transform !== 'none' ||
          (css.scale && css.scale !== 'none') ||
          (css.rotate && css.rotate !== 'none')
        ) {
          out.reason = 'Transformed content box requires a border-box assertion';
          break;
        }
      }
      if (out.reason) continue;
    }
    const actual = ar[key] + ar[size] / 2;
    const expected = br[key] + (br[size] + inset(l) - inset(r)) / 2;
    const offset = actual - expected;
    const evidence = {
      check,
      target,
      relativeTo,
      box,
      axis: key,
      actual,
      expected,
      offset,
      tolerancePx,
      direction: Math.sign(offset),
      rect: ar,
      role: el.localName,
      sourceConfidence: 'contract',
    };
    (out.assertions ??= []).push(evidence);
    if (Math.abs(offset) > tolerancePx) issues.push(evidence);
  }
  if (strict) {
    const controls = document.querySelectorAll('button:enabled,a[href],input:enabled,[role=button]');
    for (let i = 0; i < Math.min(controls.length, 300) && review.length < 12; i++) {
      const el = controls[i],
        r = rect(el),
        style = getComputedStyle(el);
      if (
        el.closest('[inert],[aria-hidden=true],[aria-disabled=true]') ||
        r.width < 5 ||
        r.height < 5 ||
        r.x < 0 ||
        r.y < 0 ||
        r.x + r.width > innerWidth ||
        r.y + r.height > innerHeight ||
        style.visibility !== 'visible' ||
        style.pointerEvents === 'none'
      )
        continue;
      if (
        [0.2, 0.5, 0.8].every(
          (f) => !el.contains(document.elementFromPoint(r.x + r.width * f, r.y + r.height / 2)),
        )
      )
        review.push({ candidate: 'covered', target: locator(el) });
      if (
        el.scrollWidth > el.clientWidth + 1 &&
        ['clip', 'hidden'].includes(style.overflowX) &&
        style.textOverflow !== 'ellipsis' &&
        style.webkitLineClamp === 'none'
      ) {
        const range = document.createRange();
        range.selectNodeContents(el);
        if ([...range.getClientRects()].some((f) => f.right > r.x + r.width + 1 || f.left < r.x - 1))
          review.push({ candidate: 'clipped', target: locator(el) });
      }
    }
    out.reviewTruncated = controls.length > 300;
  }
  if (discover) {
    const read = (rules) => {
      for (const rule of rules) {
        if (conditions.length + containers.length >= 80) {
          out.cssTruncated = true;
          break;
        }
        const q = rule.conditionText;
        if (q && rule.constructor.name === 'CSSMediaRule' && /width/.test(q)) {
          const m = matchMedia(q);
          const widths = [];
          for (const [, n, unit] of q.matchAll(/([\d.]+)(px|rem|em)\b/g)) {
            let lo = 100,
              hi = 3840;
            while (lo < hi) {
              const mid = (lo + hi) >> 1;
              if (matchMedia('(min-width: calc(' + n + unit + ' - ' + mid + 'px + 100vw))').matches) hi = mid;
              else lo = mid + 1;
            }
            if (unit === 'px') lo = Math.ceil(Number(n));
            if (lo > 100 && lo < 3840) widths.push(lo);
          }
          conditions.push({ query: q.slice(0, 256), matches: m.matches, widths });
        }
        if (q && rule.constructor.name === 'CSSContainerRule')
          containers.push({ query: q.slice(0, 256), name: rule.containerName });
        if (rule.cssRules) read(rule.cssRules);
      }
    };
    for (const sheet of document.styleSheets) {
      try {
        read(sheet.cssRules);
      } catch {
        out.cssUnavailable = true;
      }
    }
    if (containers.length) {
      const nodes = document.body.getElementsByTagName('*');
      for (let i = 0; i < Math.min(nodes.length, 4000); i++) {
        const el = nodes[i],
          s = getComputedStyle(el);
        if (s.containerType === 'normal') continue;
        for (const c of containers)
          if (!c.name || s.containerName.split(' ').includes(c.name)) {
            const size = el.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight);
            if (!c.target) {
              c.target = locator(el);
              c.size = size;
            } else c.ambiguous = true;
          }
      }
    }
    out.conditions = [...new Map(conditions.map((c) => [c.query, c])).values()];
    out.containers = containers;
  }
  if (selector) {
    const el = one(selector);
    if (!el) out.reason = 'Capture selector missing, hidden or ambiguous';
    else out.target = { rect: rect(el), role: el.localName, locator: selector };
  }
  return out;
}

async function settle(page, selectors) {
  await page.waitForFunction(
    () =>
      !document.querySelector('body > script[data-krate-page]') || !!globalThis[Symbol.for('krate.router')],
  );
  await page.evaluate(async () => {
    delete window.__krateVerify;
    const boot = document.querySelector('body > script[type=module][data-krate-page]');
    if (boot?.dataset.kratePage) await import(boot.dataset.kratePage);
    await document.fonts.ready;
    await Promise.all(
      [...document.images]
        .filter((el) => {
          const r = el.getBoundingClientRect();
          return r.width && r.bottom > 0 && r.top < innerHeight;
        })
        .map((el) => el.decode()),
    );
  });
  await page.waitForFunction(
    (selectors) => {
      const root = document.scrollingElement;
      if (!root || document.fonts.status !== 'loaded') return false;
      const key = [
        root.scrollWidth,
        root.scrollHeight,
        root.clientWidth,
        root.clientHeight,
        document.body.offsetHeight,
        ...Array.from(document.body.children)
          .slice(0, 40)
          .concat(selectors.map((s) => document.querySelector(s)).filter(Boolean))
          .map((el) => {
            const { x, y, width, height } = el.getBoundingClientRect();
            return [x, y, width, height].join(',');
          }),
      ].join('/');
      const pending = document
        .getAnimations()
        .some((a) => a.playState === 'running' && a.effect?.getComputedTiming().iterations !== Infinity);
      const last = window.__krateVerify;
      const count = !pending && last?.key === key ? last.count + 1 : 0;
      window.__krateVerify = { key, count };
      return count >= 3;
    },
    selectors,
    { polling: 'raf' },
  );
}

async function capture(page, c, evidence) {
  const marks = [...(input.masks || []), ...(fixture.masks || [])];
  const mask = [page.locator('input[type=password], [data-verify-sensitive]')];
  for (const s of marks) {
    const node = page.locator('css=' + s);
    if (!(await node.count())) fail('Required privacy mask missing');
    mask.push(node);
  }
  const found =
    evidence.issues.find((i) => i.target === evidence.target?.locator) ||
    evidence.target ||
    evidence.issues[0];
  const bounds = found?.rect;
  const size = await page.evaluate(() => ({
    height: document.scrollingElement.scrollHeight,
    x: scrollX,
    y: scrollY,
  }));
  let clip = { x: 0, y: 0, width: c.width, height: c.height };
  if (req.view === 'crop') {
    if (!bounds) fail('Crop requires a target or confirmed finding');
    const pad = Math.min(req.padding ?? 32, 256);
    const left = Math.max(0, Math.floor(bounds.x - pad)),
      top = Math.max(0, Math.floor(bounds.y - pad));
    clip = {
      x: left,
      y: top,
      width: Math.min(c.width, Math.ceil(bounds.x + bounds.width + pad)) - left,
      height: Math.min(c.height, Math.ceil(bounds.y + bounds.height + pad)) - top,
    };
    if (clip.width < 1 || clip.height < 1) fail('Target is outside the viewport');
  }
  const legend = {
    ...c,
    clip,
    scroll: [size.x, size.y],
    pageHeight: size.height,
    maskedSelectors: mask.length,
    regions: found ? [{ number: 1, ...found }] : [],
    private: !!fixture.storageState || fixture.private === true,
    untrusted: true,
  };
  if (req.view === 'full')
    Object.assign(legend, {
      tile: req.tile,
      tiles: Math.ceil(size.height / c.height),
      note: 'One viewport tile. Sticky content may repeat. Lazy content depends on scroll.',
    });
  const png = req.textOnly ? null : await page.screenshot({ clip, mask, scale: 'css', timeout });
  if (png) metrics.screenshots++;
  return { legend, png };
}

async function compose(browser) {
  const vision = { frames: frames.map((f) => f.legend), rendered: 'current', view: req.view || 'viewport' };
  if (!frames.length || req.textOnly) return { vision };
  const items = frames.map((f) => ({ data: f.png.toString('base64'), legend: f.legend }));
  if (input.before) items.unshift({ data: input.before, prior: true });
  if (items.length === 1 && !req.overlay && frames[0].png.length <= 1500000) {
    vision.scale = 1;
    metrics.imageBytes = frames[0].png.length;
    return { vision, image: items[0].data };
  }
  const canvas = await browser.newPage();
  try {
    const result = await canvas.evaluate(
      async ({ items, overlay }) => {
        const pictures = await Promise.all(
          items.map(async (item) => {
            const img = new Image();
            img.src = 'data:image/png;base64,' + item.data;
            await img.decode();
            return { ...item, img };
          }),
        );
        const multi = items.length > 1;
        let scale = Math.min(
          1,
          1800 / pictures.reduce((n, p) => n + p.img.width, 0),
          1600 / Math.max(...pictures.map((p) => p.img.height)),
        );
        for (let tries = 0; tries < 8; tries++, scale *= 0.72) {
          const c = document.createElement('canvas'),
            bar = multi ? 32 : 0;
          c.width = pictures.reduce((n, p) => n + Math.ceil(p.img.width * scale), 0);
          c.height = Math.ceil(Math.max(...pictures.map((p) => p.img.height)) * scale) + bar;
          const ctx = c.getContext('2d');
          ctx.fillStyle = '#151515';
          ctx.fillRect(0, 0, c.width, c.height);
          let x = 0;
          for (const { img, legend, prior } of pictures) {
            ctx.save();
            ctx.translate(x, bar);
            ctx.fillStyle = 'white';
            ctx.font = '14px sans-serif';
            if (multi) ctx.fillText(prior ? 'Before' : legend.width + ' × ' + legend.height, 6, -10);
            ctx.scale(scale, scale);
            ctx.drawImage(img, 0, 0);
            if (overlay && legend) {
              ctx.translate(-legend.clip.x, -legend.clip.y);
              for (const region of legend.regions) {
                const r = region.rect;
                ctx.strokeStyle = '#ff4a14';
                ctx.lineWidth = 2 / scale;
                ctx.strokeRect(r.x, r.y, r.width, r.height);
                ctx.fillStyle = '#ff4a14';
                ctx.fillText(String(region.number), r.x + 4, r.y + 16);
                if (region.expected !== undefined) {
                  ctx.strokeStyle = '#0085ff';
                  ctx.strokeRect(
                    region.axis === 'x' ? region.expected : 0,
                    region.axis === 'y' ? region.expected : 0,
                    region.axis === 'x' ? 1 : legend.width,
                    region.axis === 'y' ? 1 : legend.height,
                  );
                }
              }
            }
            ctx.restore();
            x += Math.ceil(img.width * scale);
          }
          const image = c.toDataURL('image/png').split(',')[1];
          if (image.length <= 2000000) return { image, scale };
        }
      },
      { items, overlay: req.overlay },
    );
    if (!result) fail('Image budget exceeded. Request a smaller crop.');
    vision.scale = result.scale;
    metrics.imageBytes = Buffer.byteLength(result.image, 'base64');
    return { vision, image: result.image };
  } finally {
    await canvas.close();
  }
}

async function inspect(browser, c, discover, confirm = false) {
  metrics.navigations++;
  const viewport = { width: c.width, height: c.height };
  const ctx = await isolated(
    browser,
    {
      viewport,
      locale: req.locale || 'en-US',
      deviceScaleFactor: 1,
      colorScheme: req.profile === 'dark' ? 'dark' : 'light',
      hasTouch: req.profile === 'touch',
      reducedMotion: req.profile === 'reduced-motion' ? 'reduce' : 'no-preference',
      storageState: fixture.storageState,
    },
    origin,
    () => metrics.blocked++,
  );
  let reason = 'Navigation or readiness failed';
  let timer;
  try {
    const page = await ctx.newPage();
    page.setDefaultTimeout(timeout);
    let broken = false;
    page.on('pageerror', () => (broken = true));
    page.on('response', (r) => {
      if (r.status() >= 400 && ['script', 'stylesheet', 'font', 'image'].includes(r.request().resourceType()))
        broken = true;
    });
    page.on('requestfailed', (r) => {
      if (['script', 'stylesheet', 'font', 'image'].includes(r.resourceType())) broken = true;
    });
    const task = async () => {
      const url = new URL(c.route, origin);
      const started = Date.now();
      const response = await page.goto(url.href, { waitUntil: 'load' });
      const loaded = Date.now();
      const valid = () => {
        const u = new URL(page.url());
        return u.origin === origin && normalized(u.pathname) === normalized(url.pathname) && !u.search;
      };
      if (!response?.ok() || !valid() || !response.headers()['content-type']?.includes('text/html'))
        fail('Unexpected response, redirect or missing page');
      if (req.profile === 'rtl') await page.evaluate(() => (document.documentElement.dir = 'rtl'));
      if (req.profile === 'large-text')
        await page.addStyleTag({ content: 'html {font-size:200%!important}' });
      if (
        req.profile === 'long-text' &&
        !(await page.evaluate(() => {
          let applied = 0;
          for (const el of document.querySelectorAll('[data-verify-long]'))
            if (!el.children.length && el.textContent) {
              el.textContent = el.textContent.repeat(2);
              applied++;
            }
          return applied;
        }))
      )
        fail('Long-text profile requires a data-verify-long leaf');
      const rules = (input.contracts || [])
        .filter(
          (rule) => normalized(rule.route) === normalized(c.route) && (rule.state || 'default') === req.state,
        )
        .flatMap((rule) => rule.assert);
      if (rules.length > 32) fail('Too many assertions');
      const selectors = [req.selector, ...rules.flatMap((rule) => [rule.target, rule.relativeTo])].filter(
        Boolean,
      );
      reason = 'Unstable layout, hydration, font or visible image not ready';
      await settle(page, selectors);
      if (fixture.steps) {
        reason = 'Fixture did not reach its declared state';
        if (!Array.isArray(fixture.steps) || fixture.steps.length > 12) fail('Use at most 12 fixture steps');
        for (const step of fixture.steps) {
          const el = page.locator('css=' + step.target);
          if (step.action === 'click') await el.click();
          else if (step.action === 'focus') await el.focus();
          else if (step.action === 'scroll') await el.scrollIntoViewIfNeeded();
          else if (step.action === 'wait') await el.waitFor({ state: 'visible' });
          else if (
            step.action === 'press' &&
            ['Tab', 'Enter', 'Escape', 'ArrowDown', 'ArrowUp', 'Space'].includes(step.key)
          )
            await el.press(step.key);
          else fail('Invalid fixture action');
        }
        await settle(page, selectors);
      }
      if (req.view === 'full') {
        if (
          !(await page.evaluate(
            (n) => n < Math.ceil(document.scrollingElement.scrollHeight / innerHeight),
            req.tile,
          ))
        )
          fail('Tile is outside the document');
        await page.evaluate((y) => scrollTo({ top: y, behavior: 'instant' }), req.tile * c.height);
        await settle(page, selectors);
      }
      if (!valid() || broken) fail('Page script, asset or final destination failed');
      if (fixture.ready) {
        reason = 'Fixture readiness selector missing';
        await page.locator('css=' + fixture.ready).waitFor({ state: 'visible' });
        await settle(page, selectors);
      }
      reason = 'Invalid layout contract or selector';
      const opts = {
        rules,
        strict: req.strict,
        selector: req.selector,
        discover,
        priorTargets: c.prior_targets,
      };
      const ready = Date.now();
      const evidence = await page.evaluate(measure, opts);
      evidence.timingMs = {
        navigation: loaded - started,
        readiness: ready - loaded,
        measurement: Date.now() - ready,
      };
      if (!valid() || broken) fail('Page changed or required resource failed during measurement');
      if (evidence.scanned) metrics.scans++;
      if (req.visual && !confirm && !evidence.reason) {
        reason = 'Capture failed. Check target and privacy masks.';
        const frame = await capture(page, c, evidence);
        const after = await page.evaluate(measure, { ...opts, discover: false });
        if (
          !valid() ||
          JSON.stringify([after.issues, after.target, after.scroll]) !==
            JSON.stringify([evidence.issues, evidence.target, evidence.scroll])
        )
          fail('Geometry changed during capture');
        frames.push(frame);
      }
      return { ...c, ...evidence };
    };
    return await Promise.race([
      task(),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error()), timeout * 2);
      }),
    ]);
  } catch (e) {
    return { ...c, reason: e.reason || reason, issues: [] };
  } finally {
    clearTimeout(timer);
    await ctx.close();
  }
}

async function main() {
  const start = Date.now();
  let browser;
  try {
    browser = await pw[engine].launch({ headless: true });
    metrics.launches++;
    metrics.launchMs = Date.now() - start;
  } catch {
    fail(
      'Browser unavailable. Run npx playwright install ' +
        engine +
        ' and check system libraries with npx playwright install-deps ' +
        engine,
    );
  }
  try {
    const rows = [];
    let omittedProbes = 0;
    const seen = new Set();
    async function batch(list, discover) {
      const todo = list.filter((c) => {
        const key = JSON.stringify([c.route, c.width, c.height]);
        if (seen.has(key)) return false;
        if (seen.size >= 4096) {
          omittedProbes++;
          return false;
        }
        seen.add(key);
        return true;
      });
      let next = 0;
      const results = [];
      const work = async () => {
        while (next < todo.length) {
          const i = next++,
            c = todo[i];
          const row = await inspect(browser, c, discover);
          if (row.issues.length) {
            metrics.replays++;
            const check = await inspect(browser, c, false, true);
            if (check.reason || JSON.stringify(check.issues) !== JSON.stringify(row.issues)) {
              row.reason = 'Independent replay did not confirm geometry';
              row.issues = [];
            }
          }
          results[i] = row;
        }
      };
      await Promise.all(Array.from({ length: req.sequential || req.visual ? 1 : 2 }, work));
      rows.push(...results);
    }
    await batch(input.cases, input.adaptive);
    if (input.adaptive) {
      const probes = [];
      for (const route of new Set(rows.map((r) => r.route))) {
        const routeRows = rows.filter((r) => r.route === route);
        const candidates = new Map();
        const add = (width, height) => {
          if (width >= 100 && width <= 2560 && !routeRows.some((r) => r.width === width))
            candidates.set(width, { route, width, height });
        };
        for (const row of routeRows)
          for (const cond of row.conditions || [])
            for (const n of cond.widths) for (const d of [-1, 0, 1]) add(n + d, 900);
        for (const row of routeRows)
          for (const c of row.containers || []) {
            const m = c.query.match(/([\d.]+)px/);
            if (m && c.target && !c.ambiguous) add(Math.round(row.width + Number(m[1]) - c.size), row.height);
          }
        const plan = [...candidates.values()];
        probes.push(...plan.slice(0, 12));
        if (plan.length > 12) {
          routeRows[0].unprobed = plan.slice(12).map((c) => c.width);
          omittedProbes += plan.length - 12;
        }
      }
      await batch(probes, true);
      const refine = [];
      for (const route of new Set(rows.map((r) => r.route))) {
        const group = rows.filter((r) => r.route === route);
        const bad = group.filter((r) => r.issues.length);
        for (const r of bad.slice(0, 2))
          for (const d of [-1, 1]) refine.push({ route, width: r.width + d, height: r.height });
        const conditions = group.flatMap((r) => r.conditions || []);
        group[0].unresolved = [
          ...new Set(
            conditions
              .filter((c) => !conditions.some((o) => o.query === c.query && o.matches !== c.matches))
              .map((c) => c.query),
          ),
        ];
        for (const c of group[0].containers || []) {
          const m = c.query.match(/([\d.]+)px/);
          const samples = group
            .flatMap((r) => r.containers || [])
            .filter((o) => o.target === c.target && !o.ambiguous)
            .map((o) => o.size);
          if (!c.target || !m || Math.min(...samples) >= +m[1] || Math.max(...samples) <= +m[1])
            group[0].unresolved.push(c.query);
        }
      }
      await batch(refine, false);
    }
    const encoding = Date.now();
    const visual =
      frames.length === input.cases.length && !rows.some((r) => r.reason) ? await compose(browser) : {};
    metrics.encodingMs = Date.now() - encoding;
    metrics.elapsedMs = Date.now() - start;
    send({
      cases: rows,
      omittedProbes,
      engine,
      browserVersion: browser.version(),
      locale: req.locale || 'en-US',
      metrics,
      ...visual,
    });
  } finally {
    await browser.close();
  }
}
main().catch((e) =>
  send({ error: e.reason || 'Browser verification failed. Check Playwright 1.48+ and project fixtures.' }),
);
