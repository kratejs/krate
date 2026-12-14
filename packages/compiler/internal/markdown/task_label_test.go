package markdown

import (
	"strings"
	"testing"

	"golang.org/x/net/html"
)

func TestMarkdownTaskAccessibleNames(t *testing.T) {
	src := "- [x] Review **first** &amp; \"second\" [item](https://example.com)\n  - [ ] Include `code`\n- [ ] Café 42\n"
	check := func(t *testing.T, output string) {
		t.Helper()
		root, err := html.Parse(strings.NewReader(output))
		if err != nil {
			t.Fatal(err)
		}
		var labels []string
		for node := range root.Descendants() {
			if node.Data != "input" {
				continue
			}
			if node.NextSibling == nil || node.NextSibling.Type != html.TextNode || !strings.HasPrefix(node.NextSibling.Data, " ") {
				t.Fatalf("task markup lost the space before its text: %s", output)
			}
			attrs := map[string]string{}
			for _, a := range node.Attr {
				attrs[a.Key] = a.Val
			}
			_, checked := attrs["checked"]
			want := 3
			if checked {
				want++
			}
			if _, ok := attrs["disabled"]; !ok || checked != (len(labels) == 0) || attrs["type"] != "checkbox" || len(attrs) != want {
				t.Fatalf("changed task control: %s", output)
			}
			labels = append(labels, attrs["aria-label"])
		}
		if got := strings.Join(labels, "|"); got != `Review first & "second" item|Include code|Café 42` {
			t.Fatalf("unexpected names %q in %s", got, output)
		}
	}
	cfg := DefaultConfig()
	check(t, RenderToHTML(src, cfg))
	check(t, Compile(src, cfg, Options{}).StaticHTML(cfg))
	cfg.GFM = false
	if strings.Contains(RenderToHTML(src, cfg), "<input") {
		t.Fatal("task renderer ran with GFM disabled")
	}
}
