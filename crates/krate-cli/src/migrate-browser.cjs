// One Chromium per verification, with a fresh context for each route.
const { chromium } = require('playwright')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')

const { origin, routes, responsive, original, threshold = 1 } = JSON.parse(fs.readFileSync(0, 'utf8'))
async function inspect(browser, origin, route, viewport, migrated) {
  const page = await browser.newPage({ serviceWorkers: 'block', viewport, reducedMotion: 'reduce', deviceScaleFactor: 1 })
  const expectedOrigin = new URL(origin).origin
  const result = {}
  const errors = new Set()
  const deadline = setTimeout(() => {
    errors.add('Timed out waiting for the page to mount')
    void page.close().catch(() => {})
  }, 120000)
  try {
    page.setDefaultTimeout(60000)
    await page.context().route('**/*', request => {
      const url = new URL(request.request().url())
      return url.origin === expectedOrigin || ['data:', 'blob:'].includes(url.protocol)
        ? request.continue() : request.abort()
    })
    page.on('pageerror', e => errors.add(e.message.slice(0, 300)))
    page.on('console', m => {
      if (m.type() === 'error' && /hydration|hydrating|hydrated|island/i.test(m.text()))
        errors.add(m.text().slice(0, 300))
    })
    const response = await page.goto(origin + route)
    if (!response || !response.ok()) errors.add('Navigation failed')
    if (response?.request().redirectedFrom()) errors.add('Navigation redirected')
    if (response?.headers()['content-type']?.includes('text/html')) {
      if (migrated) await page.waitForFunction(() =>
        !document.querySelector('body > script[type=module][data-krate-page]') ||
        Boolean(globalThis[Symbol.for('krate.router')]))
      await page.evaluate(async isKrate => {
        const boot = document.querySelector('body > script[type=module][data-krate-page]')
        const entry = boot?.dataset.kratePage || document.querySelector('body > script[type=module][src]')?.src
        if (isKrate && entry) await import(entry)
        await document.fonts.ready
      }, migrated)
      // Allow lazy islands to start, then await the mounted handles.
      await page.waitForLoadState('networkidle')
      await page.evaluate(async () => {
        const hosts = [...document.querySelectorAll('krate-island')]
        await Promise.all(hosts.map(host => host.__krateHandle?.ready))
      })
      if (await page.locator('[data-krate-island-error]').count())
        errors.add('Island failed to load')
      if (responsive || original) {
        const data = await page.evaluate(() => ({
          overflow: Math.max(0, document.documentElement.scrollWidth - document.documentElement.clientWidth),
          pageHeight: document.documentElement.scrollHeight,
          // oxlint-disable-next-line unicorn/prefer-dom-node-text-content -- Only compare rendered text.
          text: document.body.innerText.trim().replace(/\s+/g, ' '),
          title: document.title,
        }))
        Object.assign(result, data)
        if (original || data.overflow > 1)
          result.png = await page.screenshot({
            animations: 'disabled', caret: 'hide', scale: 'css',
            fullPage: true,
            clip: { x: 0, y: 0, width: viewport.width, height: Math.min(4096, data.pageHeight) },
          })
      }
    }
  } catch (error) {
    errors.add(error.message.slice(0, 300))
  } finally {
    clearTimeout(deadline)
    await page.close().catch(() => {})
  }
  return { ...result, errors: [...errors].slice(0, 5) }
}

// Decode both PNGs in a clean document. Site scripts cannot affect the comparison.
async function difference(page, left, right) {
  return page.evaluate(async images => {
    const canvas = document.createElement('canvas')
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    const pixels = []
    for (const data of images) {
      const img = new Image()
      img.src = 'data:image/png;base64,' + data
      await img.decode()
      canvas.width = img.width
      canvas.height = img.height
      ctx.drawImage(img, 0, 0)
      pixels.push(ctx.getImageData(0, 0, img.width, img.height).data)
    }
    const [a, b] = pixels
    // Both captures use the same viewport width. Count unmatched rows once.
    let changed = Math.abs(a.length - b.length) / 4
    const shared = Math.min(a.length, b.length)
    for (let i = 0; i < shared; i += 4) {
      if (Math.max(Math.abs(a[i]-b[i]), Math.abs(a[i+1]-b[i+1]), Math.abs(a[i+2]-b[i+2])) > 16)
        changed++
    }
    return changed * 400 / Math.max(a.length, b.length)
  }, [left.toString('base64'), right.toString('base64')])
}

let directory
let saved = 0
function evidence(before, after) {
  if (saved >= 12) return undefined
  directory ??= fs.mkdtempSync(path.join(os.tmpdir(), 'krate-compare-'))
  const prefix = path.join(directory, String(++saved))
  if (before) fs.writeFileSync(prefix + '-original.png', before)
  fs.writeFileSync(prefix + '-migrated.png', after)
  return prefix
}

async function check(browser, decoder, route) {
  const views = []
  const errors = []
  const sizes = responsive ? [[375,812], [768,1024], [1440,900]] : [[1280,720]]
  for (const [width, height] of sizes) {
    const viewport = { width, height }
    const current = await inspect(browser, origin, route, viewport, true)
    const issues = [...current.errors]
    const view = { ...viewport, overflow: current.overflow, pageHeight: current.pageHeight }
    if ((responsive || original) && current.overflow > 1)
      issues.push('Horizontal overflow by ' + current.overflow + 'px')
    let before
    if (original) {
      before = await inspect(browser, original, route, viewport, false)
      for (const error of before.errors) issues.push('Original: ' + error)
      view.originalHeight = before.pageHeight
      if (current.pageHeight !== before.pageHeight) issues.push('Page height differs')
      if (current.text !== before.text) issues.push('Visible text differs')
      if (current.title !== before.title) issues.push('Document title differs')
      if (current.png && before.png) {
        const percent = await difference(decoder, before.png, current.png)
        view.changedPercent = Number(percent.toFixed(5))
        if (percent > threshold) issues.push('Visual change ' + view.changedPercent + '% exceeds ' + threshold + '%')
      } else {
        issues.push('Missing HTML screenshot')
      }
    }
    if (issues.length && current.png) view.evidencePrefix = evidence(before?.png, current.png)
    views.push(view)
    for (const error of issues) errors.push((responsive ? width + 'px: ' : '') + error)
  }
  return { errors, views }
}

;(async () => {
  const browser = await chromium.launch()
  try {
    const results = []
    const decoder = original ? await browser.newPage() : null
    for (const route of routes) results.push(await check(browser, decoder, route))
    process.stdout.write(JSON.stringify(results))
  } finally {
    await browser.close()
  }
})().catch(error => {
  console.error(error.message)
  process.exitCode = 1
})
