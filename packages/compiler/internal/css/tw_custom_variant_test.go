package css

import (
	"strings"
	"testing"
)

// Expected CSS follows tailwindcss 4.1.7 (`compile(...).build(classes)`),
// flattened from its nested output.
func TestTopLevelVariantDefinesCustomVariant(t *testing.T) {
	cases := []struct {
		name, src, class, want string
	}{
		{"legacy paren", `@variant dark (&:is(.dark *));`, "dark:underline", `.dark\:underline:is(.dark *)`},
		{"legacy block", `@variant hov { &:hover { @slot; } }`, "hov:underline", `.hov\:underline:hover`},
		{"custom block selector list", `@custom-variant dark { &:where(.dark, .dark *) { @slot; } }`, "dark:underline", `.dark\:underline:where(.dark, .dark *)`},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			src := "@import \"tailwindcss\";\n" + c.src + "\n.keep{color:red}"
			d := NewTailwindDirectives(t.TempDir())
			d.Add(src, "")
			if w := d.Warnings(); len(w) != 0 {
				t.Fatalf("unexpected warnings: %v", w)
			}
			g := NewTailwindGenerator()
			d.ApplyTo(&g.Theme)
			got := g.Generate(map[string]bool{c.class: true})
			if !strings.Contains(got, c.want+"{") && !strings.Contains(got, c.want+" {") {
				t.Errorf("want %q in:\n%s", c.want, got)
			}
			if strings.Contains(got, "prefers-color-scheme") {
				t.Errorf("custom dark variant should replace the media default:\n%s", got)
			}
			if out := strings.TrimSpace(StripTailwindDirectives(src)); out != ".keep{color:red}" {
				t.Errorf("strip left %q", out)
			}
		})
	}
}

func TestCustomVariantNestedBlock(t *testing.T) {
	d := NewTailwindDirectives(t.TempDir())
	d.Add(`@custom-variant hovm { @media (hover: hover) { &:hover { @slot; } } }
@custom-variant deep { &:hover { &:focus-visible { @slot; } } }`, "")
	if w := d.Warnings(); len(w) != 0 {
		t.Fatalf("unexpected warnings: %v", w)
	}
	g := NewTailwindGenerator()
	d.ApplyTo(&g.Theme)
	got := g.Generate(map[string]bool{"hovm:underline": true})
	if !strings.Contains(got, "@media (hover: hover)") || !strings.Contains(got, `.hovm\:underline:hover`) {
		t.Errorf("hovm: %s", got)
	}
	if got := g.Generate(map[string]bool{"deep:underline": true}); !strings.Contains(got, `.deep\:underline:hover:focus-visible`) {
		t.Errorf("deep: %s", got)
	}
}

// A top-level @variant block without @slot applies the variant to its body
// (it is not a definition), so it stays in the CSS for the @apply pass.
func TestTopLevelVariantBlockWithoutSlotIsKept(t *testing.T) {
	src := "@variant dark { .x { color: red; } }"
	d := NewTailwindDirectives(t.TempDir())
	d.Add(src, "")
	if len(d.Variants) != 0 {
		t.Errorf("variants = %v", d.Variants)
	}
	if StripTailwindDirectives(src) != src {
		t.Errorf("stripped a variant application")
	}
}
