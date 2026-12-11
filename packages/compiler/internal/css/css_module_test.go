package css

import (
	"strings"
	"testing"
)

func TestCSSModuleScopesClasses(t *testing.T) {
	scoped, mapping, err := ProcessModule("/proj/a.module.css", ".foo { color: red; } .bar.foo { color: blue; }")
	if err != nil {
		t.Fatal(err)
	}
	foo := mapping["foo"]
	if foo == "" || !strings.HasPrefix(foo, "foo_") {
		t.Fatalf("foo mapping = %q", foo)
	}
	if !strings.Contains(scoped, "."+foo) {
		t.Errorf("scoped class missing:\n%s", scoped)
	}
	if strings.Contains(scoped, ".foo ") || strings.Contains(scoped, ".foo{") {
		t.Errorf("unscoped .foo leaked:\n%s", scoped)
	}
}

func TestCSSModuleScopesRulesAfterLeadingComment(t *testing.T) {
	cases := map[string]string{
		"media":     "/**\n * Header\n */\n\n@media (min-width: 768px) {\n  .info { display: grid; }\n}\n",
		"supports":  "/* a */ /* b */ @supports (display: grid) { .info { display: grid; } }",
		"keyframes": "/* c */\n@keyframes fade { from { opacity: 0; } }\n.info { animation: fade 1s; }\n@media print { .info { color: red; } }",
	}
	for name, src := range cases {
		t.Run(name, func(t *testing.T) {
			scoped, mapping, err := ProcessModule("/proj/b.module.css", src)
			if err != nil {
				t.Fatal(err)
			}
			info := mapping["info"]
			if !strings.HasPrefix(info, "info_") {
				t.Fatalf("info mapping = %q, want a scoped class\n%s", info, scoped)
			}
			if strings.Contains(strings.ReplaceAll(scoped, "."+info, ""), ".info") {
				t.Errorf("an unscoped .info is left:\n%s", scoped)
			}
		})
	}
}
