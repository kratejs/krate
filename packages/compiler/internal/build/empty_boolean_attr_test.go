package build

import (
	"strings"
	"testing"
)

// TestEmptyBooleanAttributeWarns checks that a boolean attribute given the
// empty string, directly or through an object spread, is reported (KR8361)
// rather than silently left out, and that other attributes are not.
func TestEmptyBooleanAttributeWarns(t *testing.T) {
	t.Parallel()
	b, _ := scProject(t, map[string]string{"src/pages/index.tsx": `export default function Page() {
  return <main><div inert="">a</div><div {...{ inert: "" }}>b</div><div {...{ popover: "", "data-x": "" }} title="">c</div><div inert>d</div></main>;
}`})
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if n := strings.Count(out, "KR8361"); n != 2 {
		t.Errorf("want two KR8361 warnings, got %d:\n%s", n, out)
	}
}
