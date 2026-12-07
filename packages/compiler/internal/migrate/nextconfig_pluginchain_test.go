package migrate

import (
	"strings"
	"testing"
)

// A next.config exported as a function that folds plugins over a base object
// still carries that object's keys: trailingSlash and basePath must not fall
// back to the defaults silently.
func TestNextConfigPluginChainKeepsBaseObjectKeys(t *testing.T) {
	for name, cfg := range map[string]string{
		"block body": `const withNothing = (c) => c;
module.exports = () => {
  const plugins = [withNothing];
  return plugins.reduce((acc, next) => next(acc), { trailingSlash: true, basePath: '/docs' });
};`,
		"expression body": `const withNothing = (c) => c;
const base = { trailingSlash: true, basePath: '/docs' };
export default () => [withNothing].reduce((acc, next) => next(acc), base);`,
		"returned call": `const withNothing = (c) => c;
module.exports = () => { return withNothing({ trailingSlash: true, basePath: '/docs' }); };`,
	} {
		rep := scanConfig(t, map[string]string{"next.config.js": cfg})
		body := configBody(t, rep)
		if !strings.Contains(body, `"trailingSlash": "always"`) || !strings.Contains(body, `"basePath": "/docs"`) {
			t.Errorf("%s: base object keys were dropped:\n%s", name, body)
		}
	}
}

// When the config cannot be read at all, the manual item says which keys fell
// back to defaults instead of naming only redirects and headers.
func TestNextConfigUnreadableNamesDefaultedKeys(t *testing.T) {
	rep := scanConfig(t, map[string]string{"next.config.js": `module.exports = require('./shared-config');`})
	var found bool
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "could not be proven static") {
			found = true
			if !strings.Contains(m.Hint, "trailingSlash") || !strings.Contains(m.Hint, "basePath") {
				t.Errorf("hint does not name trailingSlash and basePath: %q", m.Hint)
			}
		}
	}
	if !found {
		t.Fatalf("no manual item for an unreadable config: %+v", rep.Manual)
	}
	if body := configBody(t, rep); !strings.Contains(body, `"trailingSlash": "never"`) {
		t.Errorf("default trailingSlash changed:\n%s", body)
	}
}
