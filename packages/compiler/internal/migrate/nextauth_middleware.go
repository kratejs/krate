package migrate

import (
	"path"
	"regexp"
	"strings"
)

// Auth.js v5 protects routes by exporting its auth function as the middleware:
// `export default NextAuth(config).auth`, `export { auth as middleware }` or
// `export default auth`. Under Auth.js, auth(request) runs the authorized
// callback; under @krate/auth it returns the session, so these exports would
// protect nothing. They become the @krate/auth middleware, which runs the same
// callback (auth.middleware is the instance middleware, also on a destructured
// auth). The wrapper form auth((req) => ...) works unchanged.

var (
	// authReexport matches `export { auth as middleware } from './auth'` (or
	// proxy/default, with or without a from clause).
	authReexport = regexp.MustCompile(`(?m)^([ \t]*)export\s*\{\s*auth\s+as\s+(middleware|proxy|default)\s*,?\s*\}\s*(?:from\s*(["'][^"'\n]+["']))?[ \t]*;?`)
	// authDefaultExport matches `export default auth;` (not a call).
	authDefaultExport = regexp.MustCompile(`(?m)^([ \t]*)export\s+default\s+auth[ \t]*(?:;|$)`)
	defineAuthCall    = regexp.MustCompile(`\bdefineAuth\s*\(`)
	authWrapperOnly   = regexp.MustCompile(`\bauth\s*\(\s*(?:async\s*)?(?:function\b|\([^)]*\)\s*=>|[A-Za-z_$][\w$]*\s*=>)`)
)

func isMiddlewareFile(label string) bool {
	base := path.Base(strings.ReplaceAll(label, "\\", "/"))
	if i := strings.IndexByte(base, '.'); i >= 0 {
		base = base[:i]
	}
	return base == "middleware" || base == "proxy"
}

// portAuthMiddlewareExports rewrites the Auth.js middleware exports of a
// middleware or proxy file. It runs after NextAuth( has become defineAuth(.
func portAuthMiddlewareExports(src, label string) (string, []string) {
	var rewrites []string
	if isMiddlewareFile(label) {
		// defineAuth(config).auth as a value: the instance middleware instead.
		var b strings.Builder
		last := 0
		changed := false
		for _, loc := range defineAuthCall.FindAllStringIndex(src, -1) {
			if loc[0] < last {
				continue
			}
			end, ok := matchBracket(src, loc[1]-1)
			if !ok {
				continue
			}
			rest := src[end+1:]
			trimmed := strings.TrimLeft(rest, " \t\r\n")
			if !strings.HasPrefix(trimmed, ".auth") {
				continue
			}
			after := strings.TrimLeft(trimmed[len(".auth"):], " \t")
			if after != "" && (isIdentByte(after[0]) || after[0] == '(') {
				continue
			}
			dot := end + 1 + (len(rest) - len(trimmed))
			b.WriteString(src[last:dot])
			b.WriteString(".middleware")
			last = dot + len(".auth")
			changed = true
		}
		if changed {
			b.WriteString(src[last:])
			src = b.String()
			rewrites = append(rewrites, "defineAuth(...).auth became defineAuth(...).middleware: Auth.js runs the authorized callback when its auth is the middleware, the @krate/auth middleware does the same")
		}
		if authReexport.MatchString(src) {
			src = authReexport.ReplaceAllStringFunc(src, func(m string) string {
				sub := authReexport.FindStringSubmatch(m)
				indent, as, from := sub[1], sub[2], sub[3]
				out := ""
				if from != "" {
					out = indent + "import { auth } from " + from + ";\n"
				}
				if as == "default" {
					return out + indent + "export default auth.middleware;"
				}
				return out + indent + "export const middleware = auth.middleware;"
			})
			rewrites = append(rewrites, "export { auth as middleware } became auth.middleware, the @krate/auth middleware that runs the authorized callback")
		}
		if authDefaultExport.MatchString(src) {
			src = authDefaultExport.ReplaceAllString(src, "${1}export default auth.middleware;")
			rewrites = append(rewrites, "export default auth became auth.middleware, the @krate/auth middleware that runs the authorized callback")
		}
	}
	if authWrapperOnly.MatchString(src) {
		rewrites = append(rewrites, "auth((req) => ...) works unchanged: @krate/auth runs the authorized callback, then the handler with the session on req.auth")
	}
	return src, rewrites
}
