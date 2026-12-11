package build

import (
	"regexp"
	"testing"
)

// TestBuildClockInStaticPageShipsNoScript checks that a page with no state
// that reads the build clock or Math.random keeps the build-time value as
// final instead of hydrating to compute it again.
func TestBuildClockInStaticPageShipsNoScript(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `function now() { var d = new Date(); return d.getFullYear() + "-" + (d.getMonth() + 1); }
export default function Page() {
  return <main><p id="a">{now()}</p><p id="b">{String(Date.now() > 0)}</p><p id="c">{Math.random() < 1 ? "r" : "s"}</p></main>;
}`,
	})
	if js != "" {
		t.Errorf("a page with no state should ship no script:\n%s", js)
	}
	for _, re := range []string{
		`<p id="a">(<!--k:\w+-->)?\d{4}-\d{1,2}(<!--/k:\w+-->)?</p>`,
		`<p id="b">(<!--k:\w+-->)?true(<!--/k:\w+-->)?</p>`,
		`<p id="c">(<!--k:\w+-->)?r(<!--/k:\w+-->)?</p>`,
	} {
		if !regexp.MustCompile(re).MatchString(html) {
			t.Errorf("want %s in:\n%s", re, html)
		}
	}
}
