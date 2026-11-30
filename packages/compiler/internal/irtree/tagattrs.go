package irtree

import (
	"slices"
	"strings"
)

// TagAttr is one attribute of a rendered opening tag.
type TagAttr struct{ Name, Value, Raw string }

// TagAttrs is the parsed attribute text of a rendered opening tag.
type TagAttrs struct {
	Attrs []TagAttr
	Tail  string
}

// SplitTagAttrs splits the attribute text of an opening tag (everything after
// the tag name) into attributes, quoted or not. A trailing "/" is kept as tail.
func SplitTagAttrs(s string) TagAttrs {
	var out TagAttrs
	i := 0
	for i < len(s) {
		for i < len(s) && strings.ContainsRune(" \t\r\n", rune(s[i])) {
			i++
		}
		if i >= len(s) {
			break
		}
		if s[i] == '/' {
			out.Tail = " " + strings.TrimSpace(s[i:])
			break
		}
		j := i
		for j < len(s) && !strings.ContainsRune(" \t\r\n=/>", rune(s[j])) {
			j++
		}
		a := TagAttr{Name: s[i:j]}
		k := j
		if k < len(s) && s[k] == '=' {
			k++
			if k < len(s) && (s[k] == '"' || s[k] == '\'') {
				q := s[k]
				m := strings.IndexByte(s[k+1:], q)
				if m < 0 {
					m = len(s) - k - 1
				}
				a.Value = s[k+1 : k+1+m]
				k += m + 2
			} else {
				m := k
				for m < len(s) && !strings.ContainsRune(" \t\r\n>", rune(s[m])) {
					m++
				}
				a.Value = s[k:m]
				k = m
			}
		}
		if k > len(s) {
			k = len(s)
		}
		a.Raw = strings.TrimSpace(s[i:k])
		out.Attrs = append(out.Attrs, a)
		i = k
	}
	return out
}

// MergeRootAttrs adds the attributes in attrs (rendered attribute text) that
// the first opening tag of html lacks, and the class tokens its class lacks.
// html is returned unchanged when it does not start with an element.
func MergeRootAttrs(html, attrs string) string {
	start := len(html) - len(strings.TrimLeft(html, " \t\r\n"))
	if start+1 >= len(html) || html[start] != '<' {
		return html
	}
	if c := html[start+1]; !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z') {
		return html
	}
	end := strings.IndexByte(html[start:], '>')
	if end < 0 {
		return html
	}
	end += start
	tag := html[start+1 : end]
	nameEnd := strings.IndexAny(tag, " \t\r\n/")
	if nameEnd < 0 {
		nameEnd = len(tag)
	}
	have := SplitTagAttrs(tag[nameEnd:])
	index := make(map[string]int, len(have.Attrs))
	for i, a := range have.Attrs {
		index[a.Name] = i
	}
	var extra strings.Builder
	changed := false
	for _, a := range SplitTagAttrs(attrs).Attrs {
		i, dup := index[a.Name]
		switch {
		case !dup:
			extra.WriteString(" " + a.Raw)
			index[a.Name] = -1
			changed = true
		case a.Name == "class" && i >= 0:
			cur := &have.Attrs[i]
			tokens := strings.Fields(cur.Value)
			for _, tok := range strings.Fields(a.Value) {
				if !slices.Contains(tokens, tok) {
					tokens = append(tokens, tok)
					changed = true
				}
			}
			cur.Value = strings.Join(tokens, " ")
			cur.Raw = `class="` + cur.Value + `"`
		}
	}
	if !changed {
		return html
	}
	var b strings.Builder
	b.WriteString(html[:start+1])
	b.WriteString(tag[:nameEnd])
	for _, a := range have.Attrs {
		b.WriteString(" " + a.Raw)
	}
	b.WriteString(extra.String())
	b.WriteString(have.Tail)
	b.WriteString(html[end:])
	return b.String()
}
