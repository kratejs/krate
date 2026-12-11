package build

import (
	"strings"
	"testing"
)

// TestLocaleFormattingInStaticPageWarns checks that a value of a page with
// no state that formats with Intl or an unmodelled locale is reported
// (KR8358) instead of silently rendering empty.
func TestLocaleFormattingInStaticPageWarns(t *testing.T) {
	t.Parallel()
	b, _ := scProject(t, map[string]string{"src/pages/index.tsx": `function wd(locale: string) {
  return new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" }).format(new Date(Date.UTC(2023, 0, 1)));
}
export default function Page() {
  return <main><p>{wd("en-US")}</p><p>{new Date(Date.UTC(2026, 10, 29)).toLocaleDateString("en-GB", { timeZone: "UTC" })}</p><p>{new Date(Date.UTC(2026, 10, 29)).toLocaleDateString("en-US", { timeZone: "UTC" })}</p></main>;
}`})
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if n := strings.Count(out, "KR8358"); n != 2 {
		t.Errorf("want two KR8358 warnings, got %d:\n%s", n, out)
	}
	if !strings.Contains(out, "index.tsx:5:20") || !strings.Contains(out, "Intl.DateTimeFormat") {
		t.Errorf("warning should locate the call and name Intl:\n%s", out)
	}
}
