package build

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// Hold the actual overlay script until a new document has already been
// built. No further edits are allowed to rescue the stale first navigation.
func TestBrowserDevReloadBetweenDocumentAndSubscription(t *testing.T) {
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER to run")
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	d := startDevRun(t, map[string]string{"src/pages/index.tsx": devPage("before")})
	ctx, cancel := context.WithTimeout(t.Context(), 45*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "node", "-e", `
const { writeFile } = require('node:fs/promises');
const { setTimeout: sleep } = require('node:timers/promises');
const [engine, base, file, next] = process.argv.slice(1);
(async () => {
  const browser = await require('playwright')[engine].launch();
  try {
    const page = await browser.newPage();
    let held = false, connections = 0;
    page.on('request', req => {
      if (new URL(req.url()).pathname === '/__krate/hotreload') connections++;
    });
    await page.route('**/chunks/krate-dev.js*', async route => {
      if (held) return route.continue();
      held = true;
      const script = await route.fetch();
      await writeFile(file, next);
      for (let i = 0; i < 200; i++) {
        if ((await (await fetch(base)).text()).includes('after-edit')) {
          return route.fulfill({ response: script });
        }
        await sleep(50);
      }
      throw new Error('the watcher never rebuilt the document');
    });
    const initial = await page.goto(base, { waitUntil: 'commit' });
    const timing = initial.headers()['server-timing'];
    if (!timing?.includes('krate-revision')) throw new Error('missing document revision: ' + timing);
    await page.getByRole('heading', { name: 'after-edit' }).waitFor({ timeout: 20000 });
    await sleep(500);
    if (!held || connections !== 2) throw new Error('expected one catch-up navigation, got ' + connections + ' streams');
  } finally { await browser.close(); }
})().catch(err => { console.error(err); process.exitCode = 1; });
`, browser, d.base, filepath.Join(d.root, "src", "pages", "index.tsx"), devPage("after-edit"))
	if out, err := cmd.CombinedOutput(); err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser did not catch up: %v\n%s", err, out)
	}
}
