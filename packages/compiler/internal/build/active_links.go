package build

import (
	"io"
	"net/url"
	"strings"

	"golang.org/x/net/html"
)

// markActiveLinks stamps aria-current="page" and data-krate-active on compiled
// <Link> anchors (a[data-krate-link]) matching pageRoute. This matches the
// client router's updateActiveLinks rules so zero-JS pages and initial loads
// carry the same active-link attributes without waiting for client JS.
func markActiveLinks(doc, pageRoute, basePath string) string {
	if pageRoute == "" || strings.Contains(pageRoute, "[") || !strings.Contains(doc, "data-krate-link") {
		return doc
	}
	currentPath := normLinkPath(stripLinkBase(pageRoute, basePath))
	if currentPath == "" {
		return doc
	}
	// Resolve relative hrefs against the page's route path (with trailing slash
	// matching how the page is served, e.g. /about/ for /about).
	resolveBase := pageRoute
	if !strings.HasPrefix(resolveBase, "/") {
		resolveBase = "/" + resolveBase
	}
	if !strings.HasSuffix(resolveBase, "/") {
		resolveBase += "/"
	}

	z := html.NewTokenizer(strings.NewReader(doc))
	var out strings.Builder
	out.Grow(len(doc) + 64)
	changed := false

	for {
		tt := z.Next()
		if tt == html.ErrorToken {
			if z.Err() != io.EOF {
				return doc
			}
			break
		}
		raw := string(z.Raw())
		if tt != html.StartTagToken {
			out.WriteString(raw)
			continue
		}
		name, hasAttr := z.TagName()
		if string(name) != "a" || !hasAttr {
			out.WriteString(raw)
			continue
		}
		var (
			isKrateLink    bool
			href           string
			hasAriaCurrent bool
			hasActive      bool
		)
		for hasAttr {
			k, v, more := z.TagAttr()
			hasAttr = more
			switch string(k) {
			case "data-krate-link":
				isKrateLink = true
			case "href":
				href = string(v)
			case "aria-current":
				hasAriaCurrent = true
			case "data-krate-active":
				hasActive = true
			}
		}
		if !isKrateLink {
			out.WriteString(raw)
			continue
		}
		target := resolveLinkTarget(href, resolveBase, basePath)
		active := linkActiveKind(target, currentPath)
		if active == "" {
			out.WriteString(raw)
			continue
		}
		var extra strings.Builder
		if active == "exact" && !hasAriaCurrent {
			extra.WriteString(` aria-current="page"`)
		}
		if !hasActive {
			extra.WriteString(` data-krate-active="`)
			extra.WriteString(active)
			extra.WriteByte('"')
		}
		if extra.Len() == 0 || !strings.HasSuffix(raw, ">") {
			out.WriteString(raw)
			continue
		}
		insertAt := len(raw) - 1
		if insertAt > 0 && raw[insertAt-1] == '/' {
			insertAt--
		}
		out.WriteString(raw[:insertAt])
		out.WriteString(extra.String())
		out.WriteString(raw[insertAt:])
		changed = true
	}

	if !changed {
		return doc
	}
	return out.String()
}

func normLinkPath(p string) string {
	if p == "" {
		return ""
	}
	if !strings.HasPrefix(p, "/") {
		p = "/" + p
	}
	if len(p) > 1 && strings.HasSuffix(p, "/") {
		p = strings.TrimRight(p, "/")
		if p == "" {
			return "/"
		}
	}
	return p
}

func stripLinkBase(p, base string) string {
	if base == "" {
		return p
	}
	bp := "/" + strings.Trim(base, "/")
	if bp == "/" {
		return p
	}
	if p == bp {
		return "/"
	}
	if strings.HasPrefix(p, bp+"/") {
		return p[len(bp):]
	}
	return p
}

func resolveLinkTarget(href, resolveBase, basePath string) string {
	href = strings.TrimSpace(href)
	if href == "" || strings.HasPrefix(href, "#") {
		return ""
	}
	baseURL := &url.URL{Scheme: "https", Host: "krate.local", Path: resolveBase}
	u, err := baseURL.Parse(href)
	if err != nil || u.Host != "krate.local" {
		return ""
	}
	return normLinkPath(stripLinkBase(u.Path, basePath))
}

func linkActiveKind(target, currentPath string) string {
	if target == "" {
		return ""
	}
	if target == currentPath {
		return "exact"
	}
	if target != "/" && strings.HasPrefix(currentPath, target+"/") {
		return "segment"
	}
	return ""
}
