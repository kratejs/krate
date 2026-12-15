package build

import (
	"bytes"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"golang.org/x/net/html"
)

// Only change literal leaves under the app root. Require matching structure,
// attributes, scripts, styles and hydration markers everywhere else.
type devTextPatch struct {
	Path    []int  `json:"path"`
	Tag     string `json:"tag"`
	Key     string `json:"key"`
	Before  string `json:"before"`
	After   string `json:"after"`
	OldWrap string `json:"oldWrap"`
	NewWrap string `json:"newWrap"`
}

func devLeaf(n *html.Node) (text, wrap string, ok bool) {
	c := n.FirstChild
	if c == nil || c.NextSibling != nil {
		return
	}
	if c.Type == html.ElementNode && len(c.Attr) == 0 && c.Namespace == "" {
		switch c.Data {
		case "strong", "em", "b", "i", "small", "mark":
			wrap = c.Data
		default:
			return
		}
		c = c.FirstChild
	}
	if c == nil || c.NextSibling != nil || c.Type != html.TextNode || len(c.Data) > 1024 {
		return
	}
	return c.Data, wrap, true
}

func devLabelPatch(before, after []byte) []devTextPatch {
	if len(before) == 0 || len(after) == 0 || bytes.Equal(before, after) {
		return nil
	}
	old, err := html.Parse(bytes.NewReader(before))
	if err != nil {
		return nil
	}
	next, err := html.Parse(bytes.NewReader(after))
	if err != nil {
		return nil
	}
	var changes []devTextPatch
	roots := 0
	var visit func(*html.Node, *html.Node, []int, bool) bool
	visit = func(a, b *html.Node, path []int, blocked bool) bool {
		if a.Type != b.Type || a.Namespace != b.Namespace || a.Data != b.Data || !slices.Equal(a.Attr, b.Attr) || len(path) > 64 {
			return false
		}
		if a.Type != html.ElementNode && a.Type != html.DocumentNode {
			return true
		}
		key := ""
		for _, attr := range a.Attr {
			switch attr.Key {
			case "id":
				if attr.Val == "root" && a.Data == "div" {
					roots++
					path = []int{}
				}
			case "data-k":
				key = attr.Val
			case "contenteditable":
				blocked = true
			}
		}
		switch a.Data {
		case "template", "noscript", "script", "style", "textarea", "select", "iframe":
			blocked = true
		}
		blocked = blocked || a.Namespace != "" || strings.Contains(a.Data, "-")
		if path != nil && !blocked {
			switch a.Data {
			case "button", "p", "span", "h1", "h2", "h3", "h4", "h5", "h6", "label", "strong", "em", "b", "i", "small", "mark", "a", "li", "summary", "figcaption", "div":
				x, u, xok := devLeaf(a)
				y, v, yok := devLeaf(b)
				if xok && yok && (x != y || u != v) {
					if len(changes) >= 32 || len(key) > 128 {
						return false
					}
					changes = append(changes, devTextPatch{slices.Clone(path), a.Data, key, x, y, u, v})
					return true
				}
			}
		}
		x, y := a.FirstChild, b.FirstChild
		for i := 0; x != nil && y != nil; i++ {
			var sub []int
			if path != nil {
				sub = append(path, i)
			}
			if !visit(x, y, sub, blocked) {
				return false
			}
			x, y = x.NextSibling, y.NextSibling
		}
		return x == nil && y == nil
	}
	if !visit(old, next, nil, false) || roots != 1 {
		return nil
	}
	return changes
}

func (b *Builder) devLabelSource(route string) []byte {
	if strings.ContainsAny(route, "[]") || route == "/404" || route == "/500" {
		return nil
	}
	target := filepath.Join(b.Cfg.OutDir, route, "index.html")
	info, err := os.Stat(target)
	if err != nil || !info.Mode().IsRegular() || info.Size() > 512<<10 {
		return nil
	}
	data, _ := os.ReadFile(target)
	return data
}
