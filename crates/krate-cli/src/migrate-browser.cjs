// One Chromium per verification, with a fresh context for each route.
const { chromium } = require('playwright')
const fs = require('node:fs')

const { origin, routes } = JSON.parse(fs.readFileSync(0, 'utf8'))
async function inspect(browser, route) {
  const page = await browser.newPage({ serviceWorkers: 'block' })
  const errors = new Set()
  const deadline = setTimeout(() => {
    errors.add('Timed out waiting for the page to mount')
    void page.close().catch(() => {})
  }, 120000)
  try {
    page.setDefaultTimeout(60000)
    await page.context().route('**/*', request => {
      const url = new URL(request.request().url())
      return url.origin === origin || ['data:', 'blob:'].includes(url.protocol)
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
      await page.waitForFunction(() =>
        !document.querySelector('body > script[type=module][data-krate-page]') ||
        Boolean(globalThis[Symbol.for('krate.router')]))
      await page.evaluate(async () => {
        const boot = document.querySelector('body > script[type=module][data-krate-page]')
        const entry = boot?.dataset.kratePage || document.querySelector('body > script[type=module][src]')?.src
        if (entry) await import(entry)
        await document.fonts.ready
      })
      // Allow lazy islands to start, then await the mounted handles.
      await page.waitForLoadState('networkidle')
      await page.evaluate(async () => {
        const hosts = [...document.querySelectorAll('krate-island')]
        await Promise.all(hosts.map(host => host.__krateHandle?.ready))
      })
      if (await page.locator('[data-krate-island-error]').count())
        errors.add('Island failed to load')
    }
  } catch (error) {
    errors.add(error.message.slice(0, 300))
  } finally {
    clearTimeout(deadline)
    await page.close()
  }
  return [...errors].slice(0, 5)
}
;(async () => {
  const browser = await chromium.launch()
  try {
    const results = []
    for (const route of routes) results.push(await inspect(browser, route))
    process.stdout.write(JSON.stringify(results))
  } finally {
    await browser.close()
  }
})().catch(error => {
  console.error(error.message)
  process.exitCode = 1
})
