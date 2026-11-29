package build

import (
	"net/http"
	"strings"
	"time"
)

// mwSetCookie is the header NextResponse.next() carries when middleware set or
// deleted cookies: the same Set-Cookie lines, joined with commas, for the
// server to apply to the request it forwards (so cookies() sees them).
const mwSetCookie = "x-middleware-set-cookie"

// isMiddlewareProtocolHeader reports whether a middleware response header is
// part of Next's internal x-middleware-* protocol. Next never sends these to
// the client.
func isMiddlewareProtocolHeader(name string) bool {
	return strings.HasPrefix(strings.ToLower(name), "x-middleware-")
}

// stripMiddlewareHeaders drops the x-middleware-* headers from a middleware
// response that is sent to the client as is.
func stripMiddlewareHeaders(pairs [][2]string) [][2]string {
	out := make([][2]string, 0, len(pairs))
	for _, p := range pairs {
		if !isMiddlewareProtocolHeader(p[0]) {
			out = append(out, p)
		}
	}
	return out
}

// splitSetCookieList splits a comma-joined list of Set-Cookie values. A comma
// starts a new cookie only when a name=value pair follows it, so the comma in
// an Expires date stays inside its cookie.
func splitSetCookieList(s string) []string {
	var out []string
	start := 0
	for i := 0; i < len(s); i++ {
		if s[i] != ',' {
			continue
		}
		j := i + 1
		for j < len(s) && (s[j] == ' ' || s[j] == '\t') {
			j++
		}
		k := j
		for k < len(s) && s[k] != '=' && s[k] != ';' && s[k] != ',' && s[k] != ' ' {
			k++
		}
		if k > j && k < len(s) && s[k] == '=' {
			if part := strings.TrimSpace(s[start:i]); part != "" {
				out = append(out, part)
			}
			start = j
			i = j - 1
		}
	}
	if part := strings.TrimSpace(s[start:]); part != "" {
		out = append(out, part)
	}
	return out
}

// mergeMiddlewareCookies applies the cookies middleware set to the request
// cookies the rest of the request sees, as Next does for
// x-middleware-set-cookie: a set cookie replaces the request value, an expired
// one is removed.
func mergeMiddlewareCookies(r *http.Request, values []string) {
	type pair struct{ name, value string }
	var jar []pair
	for _, line := range r.Header.Values("Cookie") {
		for _, part := range strings.Split(line, ";") {
			part = strings.TrimSpace(part)
			if part == "" {
				continue
			}
			name, value, _ := strings.Cut(part, "=")
			jar = append(jar, pair{strings.TrimSpace(name), value})
		}
	}
	changed := false
	now := time.Now()
	for _, v := range values {
		for _, line := range splitSetCookieList(v) {
			c, err := http.ParseSetCookie(line)
			if err != nil || c.Name == "" {
				continue
			}
			expired := c.MaxAge < 0 || (!c.Expires.IsZero() && !c.Expires.After(now))
			kept := jar[:0]
			for _, p := range jar {
				if p.name != c.Name {
					kept = append(kept, p)
				}
			}
			jar = kept
			if !expired {
				jar = append(jar, pair{c.Name, c.Value})
			}
			changed = true
		}
	}
	if !changed {
		return
	}
	if len(jar) == 0 {
		r.Header.Del("Cookie")
		return
	}
	parts := make([]string, len(jar))
	for i, p := range jar {
		parts[i] = p.name + "=" + p.value
	}
	r.Header.Set("Cookie", strings.Join(parts, "; "))
}
