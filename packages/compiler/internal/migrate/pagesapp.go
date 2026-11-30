package migrate

import (
	"regexp"
	"strings"
)

var (
	nextAppImport     = regexp.MustCompile(`(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?(?:\{[^}]*\}|[A-Za-z_$][\w$]*(?:[ \t]*,[ \t]*\{[^}]*\})?)[ \t]+from[ \t]+["']next/app["'][ \t]*;?[ \t]*\r?\n?`)
	appComponentTag   = regexp.MustCompile(`<Component\b(?:[^>"'{}]|"[^"]*"|'[^']*'|\{[^{}]*\})*/>`)
	appPropsParam     = regexp.MustCompile(`\(\s*\{([^{}]*)\}\s*(?::\s*AppProps(?:<[^<>]*>)?)?\s*\)`)
	appPropsWholeName = regexp.MustCompile(`\(\s*([A-Za-z_$][\w$]*)\s*(?::\s*AppProps(?:<[^<>]*>)?)?\s*\)`)
)

// pagesAppToLayout turns a Pages Router _app into a Krate root layout: the
// page element <Component {...pageProps} /> becomes {children} and the
// ({ Component, pageProps }: AppProps) parameter becomes ({ children }).
// Providers, wrappers, effects and global CSS imports stay as written. ok is
// false, with the reason, when the shape is not one it can translate.
func pagesAppToLayout(src string) (out string, notes []string, reason string) {
	if strings.Contains(src, "extends App") || regexp.MustCompile(`\bApp\.getInitialProps\b|\bgetInitialProps\b`).MatchString(src) {
		return "", nil, "a class _app or getInitialProps cannot become a layout"
	}
	tags := appComponentTag.FindAllStringIndex(src, -1)
	if len(tags) != 1 {
		return "", nil, "the page element <Component {...pageProps} /> must appear exactly once (Component.getLayout and similar patterns are not translated)"
	}
	tag := src[tags[0][0]:tags[0][1]]
	// Inside a JSX parent the element becomes {children}; where an expression
	// is expected (return, =>, a ternary) it becomes <>{children}</>.
	repl := "{children}"
	before := strings.TrimRight(src[:tags[0][0]], " \t\r\n(")
	for _, end := range []string{"return", "=>", "?", ":", "&&", "||", "="} {
		if strings.HasSuffix(before, end) {
			repl = "<>{children}</>"
			break
		}
	}
	out = src[:tags[0][0]] + repl + src[tags[0][1]:]
	loc := appPropsParam.FindStringSubmatchIndex(out)
	if loc != nil && strings.Contains(out[loc[2]:loc[3]], "Component") {
		var rest []string
		for _, f := range strings.Split(out[loc[2]:loc[3]], ",") {
			f = strings.TrimSpace(f)
			if f != "" && f != "Component" && f != "pageProps" {
				rest = append(rest, f)
			}
		}
		if len(rest) > 0 {
			notes = append(notes, "_app props "+strings.Join(rest, ", ")+" are not passed to a Krate layout")
		}
		out = out[:loc[0]] + "({ children }: { children?: any })" + out[loc[1]:]
	} else if m := appPropsWholeName.FindStringSubmatchIndex(out); m != nil && regexp.MustCompile(`\{\s*Component\s*,\s*pageProps\s*\}\s*=\s*`+regexp.QuoteMeta(out[m[2]:m[3]])+`\b\s*;?`).MatchString(out) {
		name := out[m[2]:m[3]]
		out = regexp.MustCompile(`(?m)^[ \t]*const\s*\{\s*Component\s*,\s*pageProps\s*\}\s*=\s*`+regexp.QuoteMeta(name)+`\b\s*;?[ \t]*\r?\n?`).ReplaceAllString(out, "")
		out = out[:m[0]] + "({ children }: { children?: any })" + out[m[1]:]
	} else {
		return "", nil, "the _app parameters ({ Component, pageProps }) could not be found"
	}
	if regexp.MustCompile(`\bComponent\b`).MatchString(out) {
		return "", nil, "_app reads Component outside the page element (for example Component.getLayout)"
	}
	if regexp.MustCompile(`\bpageProps\b`).MatchString(out) {
		return "", nil, "_app reads pageProps outside the page element; a Krate layout has no page props"
	}
	if strings.Contains(tag, "{...pageProps}") && strings.Count(tag, "=") > 0 {
		notes = append(notes, "the page element "+tag+" passed extra props, which a Krate layout cannot pass to its pages")
	}
	out = nextAppImport.ReplaceAllString(out, "")
	if strings.Contains(out, "next/app") {
		return "", nil, "next/app is imported for something other than the AppProps type"
	}
	out = regexp.MustCompile(`\bAppProps\b`).ReplaceAllString(out, "{ children?: any }")
	return out, notes, ""
}
