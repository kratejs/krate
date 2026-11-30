package migrate

import (
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
)

var (
	// reactHookCall matches a hook call (useState(, React.useEffect(, a
	// custom useCart() hook) or class component state (this.setState().
	reactHookCall = regexp.MustCompile(`\b(?:React\.)?use[A-Z][A-Za-z0-9_]*\s*(?:<[^>()]*>)?\s*\(|\bthis\.setState\s*\(`)
	jsxMarkup     = regexp.MustCompile(`<[A-Za-z][A-Za-z0-9.]*[\s/>]|</[A-Za-z]`)
)

// markPagesRouterClientModules adds "use client" to the components a Pages
// Router app's pages import that use React hooks or class state. Every Pages
// Router page renders and hydrates on the client in Next.js, while in Krate a
// component without the directive renders on the server under an async page
// and fails with KR7110. Only component modules are marked (JSX and a hook
// call): a helper module stays importable from server code.
func markPagesRouterClientModules(rep *Report) {
	n := 0
	for i := range rep.Files {
		f := &rep.Files[i]
		if f.Kind != KindModule {
			continue
		}
		ext := strings.ToLower(filepath.Ext(f.Source))
		if ext != ".tsx" && ext != ".jsx" && ext != ".js" {
			continue
		}
		src := string(f.Content)
		if hasUseClientDirective(src) || hasUseServerDirective(src) || !jsxMarkup.MatchString(src) || !reactHookCall.MatchString(src) {
			continue
		}
		f.Content = []byte(insertUseClient(src))
		f.Rewrites = append(f.Rewrites, "added \"use client\": a component of a Pages Router page that uses React hooks renders on the client, as in Next.js")
		n++
	}
	if n > 0 {
		rep.Info = append(rep.Info, "Pages Router: added \"use client\" to "+strconv.Itoa(n)+" component module(s) that use React hooks or state, since Next.js renders every Pages Router page on the client; without it a component under an async page fails with KR7110")
	}
}

// hasUseServerDirective reports whether src starts with a "use server"
// directive (comments and blank lines may precede it).
func hasUseServerDirective(src string) bool {
	for _, line := range strings.Split(src, "\n") {
		t := strings.TrimSpace(line)
		switch {
		case t == "" || strings.HasPrefix(t, "//") || strings.HasPrefix(t, "/*") || strings.HasPrefix(t, "*"):
			continue
		case strings.HasPrefix(t, `"use server"`) || strings.HasPrefix(t, `'use server'`):
			return true
		}
		return false
	}
	return false
}

// insertUseClient puts the directive first, below a #! line.
func insertUseClient(src string) string {
	if strings.HasPrefix(src, "#!") {
		if i := strings.IndexByte(src, '\n'); i >= 0 {
			return src[:i+1] + "\"use client\";\n" + src[i+1:]
		}
	}
	return "\"use client\";\n" + src
}
