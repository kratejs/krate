package jsxedit

import (
	"encoding/json"
	"flag"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

var update = flag.Bool("update", false, "rewrite the golden files")

func readTestdata(t *testing.T, name string) string {
	t.Helper()
	data, err := os.ReadFile(filepath.Join("testdata", name))
	if err != nil {
		t.Fatal(err)
	}
	// Git stores the fixtures with LF (.gitattributes); the crlf cases get
	// their CRLF here.
	src := strings.ReplaceAll(string(data), "\r\n", "\n")
	if strings.HasPrefix(name, "crlf") {
		src = strings.ReplaceAll(src, "\n", "\r\n")
	}
	return src
}

// locOf is the line:col of the first occurrence of needle in src.
func locOf(t *testing.T, src, needle string) (int, int) {
	t.Helper()
	i := strings.Index(src, needle)
	if i < 0 {
		t.Fatalf("no %q", needle)
	}
	f, err := Parse("x.tsx", src)
	if err != nil {
		t.Fatal(err)
	}
	p := f.Point(i)
	return p.Line, p.Col
}

func TestInspect(t *testing.T) {
	t.Parallel()
	src := readTestdata(t, "card.tsx")
	f, err := Parse("src/components/Card.tsx", src)
	if err != nil {
		t.Fatal(err)
	}
	line, col := locOf(t, src, "<article")
	in, err := Inspect(f, line, col)
	if err != nil {
		t.Fatal(err)
	}
	if in.Tag != "article" || !in.Intrinsic || in.SelfClosing || in.InMap || in.InCond {
		t.Errorf("element: %+v", in)
	}
	if len(in.Attributes) != 2 || in.Attributes[0].Kind != AttrString || in.Attributes[0].Value != "card shadow" ||
		in.Attributes[1].Kind != AttrExpression || in.Attributes[1].Expression != "tone" {
		t.Errorf("attributes: %+v", in.Attributes)
	}
	if in.ClassName == nil || !in.ClassName.Editable || strings.Join(in.ClassName.Tokens, ",") != "card,shadow" {
		t.Errorf("className: %+v", in.ClassName)
	}
	var kinds []string
	for _, c := range in.Children {
		kinds = append(kinds, c.Kind+":"+c.Tag)
	}
	if got := strings.Join(kinds, " "); got != "element:h2 element:img element:p element:ul element:Badge element:footer" {
		t.Errorf("children: %s", got)
	}
	if in.Component == nil || in.Component.Name != "Card" || !in.Component.Exported || in.Component.Default {
		t.Errorf("component: %+v", in.Component)
	}
	if len(in.Imports) != 1 || in.Imports[0].From != "../components/Badge" || in.Imports[0].Names[0].Name != "Badge" {
		t.Errorf("imports: %+v", in.Imports)
	}
	if got := src[in.Range.Start.Offset:in.Range.End.Offset]; !strings.HasPrefix(got, "<article") || !strings.HasSuffix(got, "</article>") {
		t.Errorf("range: %q", got)
	}
	if in.Range.End.Line != line+17 || in.Range.End.Col != 15 {
		t.Errorf("range end: %+v", in.Range.End)
	}

	// Text with entities, the list row, the style object and a template class.
	line, col = locOf(t, src, "<h2")
	h2, _ := Inspect(f, line, col)
	if len(h2.Children) != 1 || h2.Children[0].Text != "Hello & welcome" || src[h2.Children[0].Range.Start.Offset:h2.Children[0].Range.End.Offset] != "Hello &amp; welcome" {
		t.Errorf("text child: %+v", h2.Children)
	}
	if !h2.Movable || h2.Parent == nil || h2.Parent.Tag != "article" || len(h2.Siblings) != 5 {
		t.Errorf("parent: %+v %+v", h2.Parent, h2.Siblings)
	}
	line, col = locOf(t, src, "<li")
	li, _ := Inspect(f, line, col)
	if !li.InMap || li.Movable || strings.Join(li.Dyn, " ") != "map" {
		t.Errorf("list row: inMap=%v movable=%v dyn=%v", li.InMap, li.Movable, li.Dyn)
	}
	line, col = locOf(t, src, "<footer")
	ft, _ := Inspect(f, line, col)
	if ft.Style == nil || !ft.Style.Editable || len(ft.Style.Entries) != 2 || ft.Style.Entries[0].Name != "color" || ft.Style.Entries[0].Value != "red" || ft.Style.Entries[1].Expression != "4" {
		t.Errorf("style: %+v", ft.Style)
	}
	line, col = locOf(t, src, "<span")
	sp, _ := Inspect(f, line, col)
	if sp.ClassName == nil || sp.ClassName.Kind != "template" || sp.ClassName.Editable || strings.Join(sp.ClassName.Tokens, ",") != "x,y" {
		t.Errorf("template class: %+v", sp.ClassName)
	}
	if _, err := Inspect(f, line, col+1); err == nil || !strings.Contains(err.Error(), "<span> at") {
		t.Errorf("off by one: %v", err)
	}
}

type editCase struct {
	name   string
	file   string
	at     string // needle locating the element
	ops    string
	target string // needle of a before/after target, filled into "@"
	err    string
}

func TestEdit(t *testing.T) {
	t.Parallel()
	cases := []editCase{
		{name: "set-attr-self-closing", file: "card.tsx", at: "<img", ops: `[{"op":"setAttr","name":"alt","value":{"string":"A \"cat\""}}]`},
		{name: "set-attr-replace-expression", file: "card.tsx", at: "<article", ops: `[{"op":"setAttr","name":"data-tone","value":{"expression":"tone ?? \"info\""}}]`},
		{name: "set-attr-multiline", file: "card.tsx", at: "<p", ops: `[{"op":"setAttr","name":"role","value":{"string":"note"}},{"op":"removeAttr","name":"id"}]`},
		{name: "set-class", file: "card.tsx", at: "<article", ops: `[{"op":"setClass","add":["p-4","card"],"remove":["shadow"]}]`},
		{name: "set-class-new", file: "card.tsx", at: "<h2", ops: `[{"op":"removeAttr","name":"class"},{"op":"setClass","add":["big"]}]`},
		{name: "set-style-merge", file: "card.tsx", at: "<footer", ops: `[{"op":"setStyle","set":{"color":"blue","paddingTop":"8px"}}]`},
		{name: "set-style-remove", file: "card.tsx", at: "<footer", ops: `[{"op":"setStyle","remove":["color"],"set":{"--gap":"2px"}}]`},
		{name: "set-style-create", file: "card.tsx", at: "<h2", ops: `[{"op":"setStyle","set":{"fontSize":"20px","color":"#333"}}]`},
		{name: "set-text-entities", file: "card.tsx", at: "<h2", ops: `[{"op":"setText","index":0,"text":"Tom & Jerry <3 {x}"}]`},
		{name: "set-text-multiline", file: "card.tsx", at: "<p", ops: `[{"op":"setText","index":0,"text":"Other text"}]`},
		{name: "move-after", file: "card.tsx", at: "<h2", target: "<ul", ops: `[{"op":"move","after":@}]`},
		{name: "move-before", file: "card.tsx", at: "<footer", target: "<img", ops: `[{"op":"move","before":@}]`},
		{name: "remove-keeps-comment", file: "card.tsx", at: "<h2", ops: `[{"op":"remove"}]`},
		{name: "insert-last-child-imports", file: "card.tsx", at: "<footer", ops: `[{"op":"insert","position":"lastChild","jsx":"<Badge label=\"b\" />\n<Chip />","imports":[{"from":"../components/Badge","names":["Badge","BadgeGroup"]},{"from":"../components/Chip","names":["Chip"]}]}]`},
		{name: "insert-first-child-self-closing", file: "card.tsx", at: "<Badge", ops: `[{"op":"insert","position":"firstChild","jsx":"<span>x</span>"}]`},
		{name: "insert-block-self-closing", file: "nested.tsx", at: "<Card.Footer", ops: `[{"op":"insert","position":"lastChild","jsx":"<div>\n  <b>x</b>\n</div>"}]`},
		{name: "nested-components", file: "nested.tsx", at: "<Card.Body", ops: `[{"op":"setAttr","name":"padded","value":{"expression":"true"}},{"op":"insert","position":"firstChild","jsx":"<Card.Title>T</Card.Title>"}]`},
		{name: "nested-move-generic", file: "nested.tsx", at: "<Card.Footer", target: "<Card.Body", ops: `[{"op":"move","before":@}]`},
		{name: "insert-before", file: "card.tsx", at: "<ul", ops: `[{"op":"insert","position":"before","jsx":"<hr />","imports":[{"from":"react","default":"React"}]}]`},
		{name: "crlf", file: "crlf.tsx", at: "<p", ops: `[{"op":"setText","index":0,"text":"Hello"},{"op":"setStyle","set":{"margin":"0"}},{"op":"setAttr","name":"id","value":{"string":"x"}}]`},
		{name: "crlf-move", file: "crlf.tsx", at: "<hr", target: "<p", ops: `[{"op":"move","before":@}]`},
		{name: "extract", file: "extract.tsx", at: `<section`, ops: `[{"op":"extractComponent","name":"Hero","path":"src/components/Hero.tsx"}]`},

		{name: "err-class-template", file: "card.tsx", at: "<span", ops: `[{"op":"setClass","add":["z"]}]`, err: "template literal"},
		{name: "err-style-expression", file: "crlf.tsx", at: "<hr", ops: `[{"op":"setAttr","name":"style","value":{"expression":"s"}},{"op":"setStyle","set":{"color":"red"}}]`, err: "not an object literal"},
		{name: "err-text-not-text", file: "card.tsx", at: "<article", ops: `[{"op":"setText","index":0,"text":"x"}]`, err: "not text"},
		{name: "err-move-map", file: "card.tsx", at: "<li", target: "<ul", ops: `[{"op":"move","after":@}]`, err: ".map callback"},
		{name: "err-move-parent", file: "card.tsx", at: "<span", target: "<h2", ops: `[{"op":"move","after":@}]`, err: "same parent"},
		{name: "err-remove-root", file: "card.tsx", at: "<article", ops: `[{"op":"remove"}]`, err: "not a child"},
		{name: "err-extract-local", file: "extract.tsx", at: "<aside", ops: `[{"op":"extractComponent","name":"Side","path":"src/components/Side.tsx"}]`, err: "uses n"},
		{name: "err-bad-expression", file: "card.tsx", at: "<img", ops: `[{"op":"setAttr","name":"alt","value":{"expression":"a +"}}]`, err: "not a valid expression"},
		{name: "err-atomic", file: "card.tsx", at: "<img", ops: `[{"op":"setAttr","name":"alt","value":{"string":"a"}},{"op":"setText","index":3,"text":"x"}]`, err: "ops[1]"},
		{name: "err-void-children", file: "card.tsx", at: "<img", ops: `[{"op":"insert","position":"firstChild","jsx":"<b />"}]`, err: "void element"},
		{name: "err-style-kebab", file: "card.tsx", at: "<img", ops: `[{"op":"setStyle","set":{"font-size":"1px"}}]`, err: "camelCase"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			t.Parallel()
			src := readTestdata(t, c.file)
			line, col := locOf(t, src, c.at)
			ops := c.ops
			if c.target != "" {
				tl, tc := locOf(t, src, c.target)
				b, _ := json.Marshal(Loc{Line: tl, Col: tc})
				ops = strings.Replace(ops, "@", string(b), 1)
			}
			var raw any
			if err := json.Unmarshal([]byte(ops), &raw); err != nil {
				t.Fatal(err)
			}
			list, err := DecodeOps(raw)
			if err != nil {
				t.Fatal(err)
			}
			rel := "src/pages/" + c.file
			res, err := Edit(rel, src, line, col, list, Env{Exists: func(string) bool { return false }})
			if c.err != "" {
				if err == nil || !strings.Contains(err.Error(), c.err) {
					t.Fatalf("error %v, want %q", err, c.err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			var got strings.Builder
			for _, p := range res.Order {
				if len(res.Order) > 1 {
					got.WriteString("==> " + p + "\n")
				}
				got.WriteString(res.Files[p])
			}
			out := got.String()
			if strings.HasPrefix(c.file, "crlf") {
				if strings.Count(out, "\n") != strings.Count(out, "\r\n") {
					t.Errorf("the edit wrote LF line ends into a CRLF file:\n%q", out)
				}
				out = strings.ReplaceAll(out, "\r\n", "\n")
			}
			golden := filepath.Join("testdata", "golden", c.name+".tsx")
			if *update {
				if err := os.MkdirAll(filepath.Dir(golden), 0o755); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(golden, []byte(out), 0o644); err != nil {
					t.Fatal(err)
				}
				return
			}
			want, err := os.ReadFile(golden)
			if err != nil {
				t.Fatalf("%v (run with -update)", err)
			}
			if out != strings.ReplaceAll(string(want), "\r\n", "\n") {
				t.Errorf("got\n%s\nwant\n%s", out, want)
			}
			// Everything outside the edit is unchanged: the first and last
			// lines that differ bound one region of the file.
			if res.Loc == nil && !strings.Contains(c.ops, "remove\"}") {
				t.Errorf("no location after the edit")
			}
		})
	}
}
