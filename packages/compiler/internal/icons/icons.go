package icons

import (
	"errors"
	"fmt"
	"html"
	"io"
	"math/rand/v2"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"
)

var (
	// Extract the inner elements of an SVG tag. Non-greedy so a crafted body
	// with multiple `</svg>` markers can't backtrack excessively.
	svgInnerRegex = regexp.MustCompile(`(?s)<svg\b[^>]*>(.*?)</svg>`)
	// viewBoxRegex pulls the viewBox off the source <svg> element so local
	// icons keep their own geometry instead of inheriting the 24x24 default.
	viewBoxRegex = regexp.MustCompile(`(?i)\bviewBox\s*=\s*["']([^"']+)["']`)
	fetchMutex   sync.Mutex // Prevents concurrent compilation steps from downloading the same icon simultaneously
)

type Icon struct {
	// Inner is the markup inside the source <svg> element (its paths, circles,
	// etc.), sanitized for safe insertion into page HTML.
	Inner string
	// ViewBox is the viewBox attribute from the source <svg> element. Empty for
	// Iconify-sourced icons, which always use the default 24x24 geometry.
	ViewBox string

	// Paint attributes copied from the source <svg> root element.
	Fill, Stroke, StrokeWidth, StrokeLinecap, StrokeLinejoin string
}

// PaintAttrs returns the root attributes an <svg> wrapper should carry so the
// icon draws the way its source intended:
//   - a source root that sets fill or stroke (a solid heroicons-style icon, or
//     an outline one) keeps exactly those values;
//   - an icon whose inner markup sets paint itself (Iconify sets do) needs
//     nothing, and forcing a stroke would outline its filled shapes;
//   - a bare icon with no paint anywhere is drawn as a 2px currentColor stroke.
func (i Icon) PaintAttrs() [][2]string {
	var out [][2]string
	add := func(k, v string) {
		if v != "" {
			out = append(out, [2]string{k, v})
		}
	}
	switch {
	case i.Fill != "" || i.Stroke != "":
		add("fill", i.Fill)
		add("stroke", i.Stroke)
		add("stroke-width", i.StrokeWidth)
	case innerSetsPaint(i.Inner):
		// The markup carries its own paint.
	default:
		add("fill", "none")
		add("stroke", "currentColor")
		add("stroke-width", "2")
	}
	add("stroke-linecap", i.StrokeLinecap)
	add("stroke-linejoin", i.StrokeLinejoin)
	return out
}

var innerPaintRe = regexp.MustCompile(`(?i)\s(?:fill|stroke)\s*=`)

func innerSetsPaint(inner string) bool { return innerPaintRe.MatchString(inner) }

// validIconName is a conservative character set for icon names/prefixes. It
// excludes path separators, "..", query strings, and control characters so a
// name can never escape the icons/ directory or inject into the Iconify URL or
// cache path.
func validIconName(s string) bool {
	if s == "" || len(s) > 64 {
		return false
	}
	for _, r := range s {
		switch {
		case r >= 'a' && r <= 'z', r >= 'A' && r <= 'Z', r >= '0' && r <= '9',
			r == '_', r == '-', r == '.':
		default:
			return false
		}
	}
	return true
}

// ResolveIcon resolves an <Icon name="..."> to sanitized SVG content.
// A name without a ":" is a project-local icon resolved from
// <root>/icons/<name>.svg - the filename registers the icon name. A name with
// a ":" is a `set:name` pair fetched from the Iconify API and cached under
// <root>/.krate/cache/icons/.
func ResolveIcon(root string, fullName string) (Icon, error) {
	if !strings.Contains(fullName, ":") {
		return resolveLocalIcon(root, fullName)
	}
	return resolveRemoteIcon(root, fullName)
}

// readCachedIcon reads and parses a cached icon file, returning its raw bytes
// too. A cache file that cannot be parsed (stale format, corruption) is
// removed so the caller re-fetches it.
func readCachedIcon(cachePath string) (Icon, []byte, bool) {
	data, err := os.ReadFile(cachePath)
	if err != nil {
		return Icon{}, nil, false
	}
	ic, perr := parseSVG(string(data))
	if perr != nil {
		// Stale/corrupt cache - drop it and re-fetch on the slow path.
		_ = os.Remove(cachePath)
		return Icon{}, nil, false
	}
	return ic, data, true
}

// writeCachedIcon stores a fetched icon. The file is written beside its final
// name and renamed into place, so another process sharing the cache never
// reads a partly written icon. A cache that cannot be written is not an
// error: the icon is fetched again next time.
func writeCachedIcon(cachePath string, data []byte) {
	dir := filepath.Dir(cachePath)
	if err := os.MkdirAll(dir, 0755); err != nil {
		return
	}
	tmp, err := os.CreateTemp(dir, ".icon-*.tmp")
	if err != nil {
		return
	}
	_, werr := tmp.Write(data)
	cerr := tmp.Close()
	if werr == nil && cerr == nil && os.Chmod(tmp.Name(), 0644) == nil && os.Rename(tmp.Name(), cachePath) == nil {
		return
	}
	_ = os.Remove(tmp.Name())
}

// SharedCacheEnv names a directory that holds fetched icons for every project
// on the machine, laid out like a project's .krate/cache/icons. A project
// whose own cache misses reads the icon from there before asking the API, and
// every fetched icon is stored in both. CI points it at a directory it keeps
// between runs, so a build with a fresh checkout makes no API requests.
const SharedCacheEnv = "KRATE_ICON_CACHE_DIR"

// sharedCachePath returns the shared cache file of an icon, or "" when no
// shared cache is configured.
func sharedCachePath(prefix, name string) string {
	dir := strings.TrimSpace(os.Getenv(SharedCacheEnv))
	if dir == "" {
		return ""
	}
	if abs, err := filepath.Abs(dir); err == nil {
		dir = abs
	}
	return filepath.Join(dir, prefix, name+".svg")
}

// resolveLocalIcon reads <root>/icons/<name>.svg, extracting the inner markup
// and preserving the file's own viewBox geometry.
func resolveLocalIcon(root string, name string) (Icon, error) {
	if !validIconName(name) {
		return Icon{}, fmt.Errorf("invalid local icon name: %q", name)
	}
	localPath := filepath.Join(root, "icons", name+".svg")
	data, err := os.ReadFile(localPath)
	if err != nil {
		return Icon{}, fmt.Errorf("local icon %q not found in icons/ (looked for %s)", name, localPath)
	}
	ic, err := parseSVG(string(data))
	if err != nil {
		return Icon{}, fmt.Errorf("local icon %q: %w", name, err)
	}
	return ic, nil
}

// resolveRemoteIcon fetches `set:name` from the Iconify API, caching the raw
// response under <root>/.krate/cache/icons/<set>/<name>.svg and, when
// KRATE_ICON_CACHE_DIR is set, in that shared cache too.
func resolveRemoteIcon(root string, fullName string) (Icon, error) {
	parts := strings.SplitN(fullName, ":", 2)
	if len(parts) != 2 {
		return Icon{}, fmt.Errorf("invalid icon name format: %s (expected set:name or a local icon name)", fullName)
	}
	prefix, name := parts[0], parts[1]
	if !validIconName(prefix) || !validIconName(name) {
		return Icon{}, fmt.Errorf("invalid icon name: %q", fullName)
	}

	cachePath := filepath.Join(root, ".krate", "cache", "icons", prefix, name+".svg")

	// 1. Fast Path: check if it's already cached on disk.
	if ic, _, ok := readCachedIcon(cachePath); ok {
		return ic, nil
	}

	// 2. Slow Path: the shared cache, then the Iconify API (Thread-safe).
	fetchMutex.Lock()
	defer fetchMutex.Unlock()

	// Double check if another thread downloaded it while we were waiting for
	// the lock.
	if ic, _, ok := readCachedIcon(cachePath); ok {
		return ic, nil
	}

	sharedPath := sharedCachePath(prefix, name)
	if sharedPath != "" && sharedPath != cachePath {
		if ic, data, ok := readCachedIcon(sharedPath); ok {
			writeCachedIcon(cachePath, data)
			return ic, nil
		}
	}

	bodyBytes, err := iconAPI.fetch(prefix, name)
	if err != nil {
		return Icon{}, err
	}

	ic, err := parseSVG(string(bodyBytes))
	if err != nil {
		return Icon{}, fmt.Errorf("malformed SVG received for %s: %w", fullName, err)
	}

	writeCachedIcon(cachePath, bodyBytes)
	if sharedPath != "" && sharedPath != cachePath {
		writeCachedIcon(sharedPath, bodyBytes)
	}

	return ic, nil
}

// Retry policy for transient Iconify API failures: network errors, 429 and
// 5xx. The public API rate limits by address, and CI runners share theirs, so
// a build must ride out a throttled spell without hammering the API.
const (
	// iconFetchAttempts is the most requests made for one icon.
	iconFetchAttempts = 6
	// iconBackoffBase doubles on every retry up to iconBackoffMax: with
	// jitter, an icon waits between 7.75s and 15.5s over its five retries.
	iconBackoffBase = 500 * time.Millisecond
	iconBackoffMax  = 8 * time.Second
	// iconWaitBudget is the most one icon waits in total. A Retry-After that
	// does not fit in what is left of it ends the retries at once.
	iconWaitBudget = 60 * time.Second
	// iconOutageCooldown is how long further icons fail without a request
	// after one ran out of retries. Without it a rate limited build would
	// retry every icon on every page in turn and take hours to fail.
	iconOutageCooldown = 30 * time.Second
)

// iconFetcher downloads icons from the Iconify API. Its fields are seams for
// the tests; fetch is called with fetchMutex held, which also guards the
// outage state.
type iconFetcher struct {
	baseURL string
	client  *http.Client
	sleep   func(time.Duration)
	now     func() time.Time
	// random returns a number in [0, 1) that spreads the retry delays.
	random func() float64

	// outageUntil and outageErr record that an icon ran out of retries: until
	// then every fetch fails with outageErr and makes no request.
	outageUntil time.Time
	outageErr   error
}

var iconAPI = &iconFetcher{
	baseURL: "https://api.iconify.design",
	client:  &http.Client{Timeout: 5 * time.Second},
	sleep:   time.Sleep,
	now:     time.Now,
	random:  rand.Float64,
}

// transientError is a failure worth retrying. retryAfter is the wait the API
// asked for, 0 when it sent none.
type transientError struct {
	msg        string
	retryAfter time.Duration
}

func (e *transientError) Error() string { return e.msg }

// fetch downloads one icon, retrying transient failures with exponential
// backoff and jitter and honouring a Retry-After header. A 404 and any other
// client error are final. When the retries run out the error says what the
// API answered and how long the build waited.
func (f *iconFetcher) fetch(prefix, name string) ([]byte, error) {
	if f.outageErr != nil {
		if f.now().Before(f.outageUntil) {
			return nil, fmt.Errorf("%w (no request made for %s:%s: the API failed moments ago)", f.outageErr, prefix, name)
		}
		f.outageErr = nil
	}

	url := fmt.Sprintf("%s/%s/%s.svg", f.baseURL, prefix, name)
	var waited time.Duration
	for attempt := 1; ; attempt++ {
		body, err := f.get(url, prefix, name)
		if err == nil {
			return body, nil
		}
		var transient *transientError
		if !errors.As(err, &transient) {
			return nil, err
		}

		delay := f.retryDelay(attempt, transient.retryAfter)
		spent := fmt.Sprintf("gave up after %d attempts over %s", attempt, waited.Round(100*time.Millisecond))
		giveUp := ""
		switch {
		case attempt >= iconFetchAttempts:
			giveUp = spent
		case waited+delay > iconWaitBudget && transient.retryAfter > 0:
			giveUp = fmt.Sprintf("%s: the API asked to wait %s", spent, transient.retryAfter.Round(time.Second))
		case waited+delay > iconWaitBudget:
			giveUp = fmt.Sprintf("%s: the next retry is %s away", spent, delay.Round(time.Second))
		}
		if giveUp != "" {
			f.outageErr = fmt.Errorf("%s; %s", transient.msg, giveUp)
			f.outageUntil = f.now().Add(iconOutageCooldown)
			return nil, f.outageErr
		}

		f.sleep(delay)
		waited += delay
	}
}

// retryDelay is the wait before the retry that follows the given attempt
// (1-based): the backoff, halved at most by the jitter. With a Retry-After the
// wait is never shorter than the API asked, and the jitter is added to it so
// parallel builds do not all return at the same instant.
func (f *iconFetcher) retryDelay(attempt int, retryAfter time.Duration) time.Duration {
	backoff := iconBackoffBase << (attempt - 1)
	if backoff <= 0 || backoff > iconBackoffMax {
		backoff = iconBackoffMax
	}
	spread := time.Duration(f.random() * float64(backoff/2))
	if retryAfter > 0 {
		return retryAfter + spread
	}
	return backoff/2 + spread
}

// get makes one request. A failure worth retrying is a *transientError.
func (f *iconFetcher) get(url, prefix, name string) ([]byte, error) {
	resp, err := f.client.Get(url)
	if err != nil {
		return nil, &transientError{msg: fmt.Sprintf("failed to reach the Iconify API: %v", err)}
	}
	body, readErr := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	resp.Body.Close()
	retryAfter := parseRetryAfter(resp.Header.Get("Retry-After"), f.now())
	switch {
	case resp.StatusCode == http.StatusNotFound:
		return nil, fmt.Errorf("icon %s:%s not found in registry", prefix, name)
	case resp.StatusCode == http.StatusTooManyRequests:
		return nil, &transientError{msg: "the Iconify API is rate limiting requests (api returned status 429)", retryAfter: retryAfter}
	case resp.StatusCode >= 500:
		return nil, &transientError{msg: fmt.Sprintf("api returned status %d", resp.StatusCode), retryAfter: retryAfter}
	case resp.StatusCode != http.StatusOK:
		return nil, fmt.Errorf("api returned status %d", resp.StatusCode)
	case readErr != nil:
		return nil, &transientError{msg: fmt.Sprintf("failed to read the Iconify API response: %v", readErr)}
	case len(body) == 1<<20:
		return nil, fmt.Errorf("icon %s:%s response exceeds 1MB", prefix, name)
	}
	return body, nil
}

// parseRetryAfter reads a Retry-After header: a number of seconds or an HTTP
// date. It returns 0 for a missing, malformed or past value.
func parseRetryAfter(v string, now time.Time) time.Duration {
	v = strings.TrimSpace(v)
	if v == "" {
		return 0
	}
	if secs, err := strconv.Atoi(v); err == nil {
		if secs <= 0 {
			return 0
		}
		// A day is far past any wait the build accepts and keeps the
		// multiplication from overflowing.
		return time.Duration(min(secs, 86400)) * time.Second
	}
	if at, err := http.ParseTime(v); err == nil {
		if d := at.Sub(now); d > 0 {
			return d
		}
	}
	return 0
}

// parseSVG extracts the inner markup and viewBox from a full SVG document and
// sanitizes the inner markup for safe insertion into page HTML.
// The disk cache may contain either a full `<svg>...</svg>` document (the raw
// Iconify API response) or bare inner markup (written by older cache writers).
// Bare inner markup - content with no <svg> root - is treated as already-inner
// so stale caches keep working.
func parseSVG(data string) (Icon, error) {
	matches := svgInnerRegex.FindStringSubmatch(data)
	if len(matches) < 2 {
		// No <svg> root: if the content looks like markup, treat it as the
		// inner markup itself (stale-cache format). Non-markup content is
		// still an error.
		if !looksLikeSVGMarkup(data) {
			return Icon{}, fmt.Errorf("malformed SVG structure (no <svg> element found)")
		}
		return Icon{Inner: sanitizeSVG(strings.TrimSpace(data))}, nil
	}
	ic := Icon{Inner: sanitizeSVG(strings.TrimSpace(matches[1]))}
	if loc := svgInnerRegex.FindStringIndex(data); loc != nil {
		if st, ok := parseStartTag(data, loc[0]); ok {
			for _, a := range st.attrs {
				v := strings.TrimSpace(html.UnescapeString(a.value))
				switch strings.ToLower(a.name) {
				case "viewbox":
					ic.ViewBox = v
				case "fill":
					ic.Fill = v
				case "stroke":
					ic.Stroke = v
				case "stroke-width":
					ic.StrokeWidth = v
				case "stroke-linecap":
					ic.StrokeLinecap = v
				case "stroke-linejoin":
					ic.StrokeLinejoin = v
				}
			}
		}
	}
	if ic.ViewBox == "" {
		if vm := viewBoxRegex.FindStringSubmatch(data); len(vm) > 1 {
			ic.ViewBox = vm[1]
		}
	}
	return ic, nil
}

// looksLikeSVGMarkup reports whether data contains SVG-ish element tags
// (<path, <g, <circle, ...) so parseSVG can distinguish a bare-inner cache file
// from truly malformed content.
func looksLikeSVGMarkup(data string) bool {
	for _, probe := range []string{"<path", "<g ", "<circle", "<rect", "<line", "<polyline", "<polygon", "<ellipse", "<svg"} {
		if strings.Contains(strings.ToLower(data), probe) {
			return true
		}
	}
	return false
}

// sanitizeSVG removes executable/embeddable content from SVG inner markup:
// <script>, <foreignObject>, <iframe> and similar embedding blocks, <style>
// blocks that import or fetch external resources, <image> elements that load
// external files, SMIL <set>/<animate> elements that target or carry a
// script-capable URL, XML comments, event handler attributes, and
// javascript:/data: URLs (including entity-encoded forms). A small state machine walks the markup because
// regexes cannot safely match tag contents across elements.
func sanitizeSVG(s string) string {
	var b strings.Builder
	for i := 0; i < len(s); {
		if s[i] != '<' {
			b.WriteByte(s[i])
			i++
			continue
		}
		// XML/HTML comment - drop it (and anything up to its terminator).
		if i+4 <= len(s) && strings.HasPrefix(s[i:], "<!--") {
			end := strings.Index(s[i+4:], "-->")
			if end < 0 {
				return b.String() // unterminated comment - drop the tail
			}
			i += 4 + end + 3
			continue
		}
		// Start tags are tokenized like the HTML parser so the sanitizer and
		// the browser agree on where a tag and its attributes end.
		if i+1 < len(s) && isSVGAlpha(s[i+1]) {
			st, ok := parseStartTag(s, i)
			if !ok {
				return b.String() // unterminated tag - drop the tail
			}
			name := strings.ToLower(st.name)
			if dropElement(name, st) {
				// Drop the whole block. Non-self-closing blocks consume through
				// their matching close tag.
				if !st.selfClosing {
					end, ok := blockEnd(s, st, name)
					if !ok {
						return b.String() // unterminated block - drop the tail
					}
					i = end
					continue
				}
				i = st.end
				continue
			}
			if name == "style" && !st.selfClosing {
				if end, ok := blockEnd(s, st, name); ok && unsafeCSS(s[st.end:end]) {
					i = end
					continue
				}
			}
			b.WriteString(st.sanitized())
			i = st.end
			continue
		}
		if i+1 >= len(s) || !(s[i+1] == '/' || s[i+1] == '!' || s[i+1] == '?') {
			b.WriteString("&lt;") // a lone '<' is text, never markup
			i++
			continue
		}
		// End tags, declarations and processing instructions carry no
		// attributes; copy them through the first unquoted '>'.
		j := i + 1
		var quote byte
		for j < len(s) {
			ch := s[j]
			if quote != 0 {
				if ch == quote {
					quote = 0
				}
			} else if ch == '"' || ch == '\'' {
				quote = ch
			} else if ch == '>' {
				break
			}
			j++
		}
		if j >= len(s) {
			return b.String() // unterminated tag - drop the tail
		}
		b.WriteString(s[i : j+1])
		i = j + 1
	}
	return b.String()
}

// dropElements are removed together with everything inside them.
var dropElements = map[string]bool{
	"script": true, "foreignobject": true, "iframe": true, "frame": true,
	"frameset": true, "embed": true, "object": true, "applet": true,
	"meta": true, "link": true, "base": true,
}

// rawTextElements do not nest: their content ends at the first close tag.
var rawTextElements = map[string]bool{"script": true, "style": true, "iframe": true}

// dropElement reports whether the start tag must be removed from the output.
func dropElement(name string, st startTag) bool {
	if dropElements[name] {
		return true
	}
	switch name {
	case "image":
		// An <image> pulls in an external file; only an in-document
		// reference or no reference is kept.
		for _, a := range st.attrs {
			an := strings.ToLower(a.name)
			if an == "href" || an == "xlink:href" {
				v := strings.TrimSpace(html.UnescapeString(a.value))
				if !strings.HasPrefix(v, "#") {
					return true
				}
			}
		}
	case "set", "animate", "animatetransform", "animatemotion":
		for _, a := range st.attrs {
			switch strings.ToLower(a.name) {
			case "attributename":
				an := strings.ToLower(strings.TrimSpace(html.UnescapeString(a.value)))
				an = strings.TrimPrefix(an, "xlink:")
				if an == "href" || an == "src" || an == "action" || strings.HasPrefix(an, "on") {
					return true
				}
			case "to", "from", "by", "values":
				if dangerousURL(a.value) {
					return true
				}
			}
		}
	}
	return false
}

// unsafeCSS reports whether CSS text imports a stylesheet or references a
// resource other than an in-document fragment such as url(#gradient).
func unsafeCSS(css string) bool {
	css = strings.ToLower(html.UnescapeString(css))
	if strings.Contains(css, "@import") || strings.Contains(css, "expression(") {
		return true
	}
	for rest := css; ; {
		i := strings.Index(rest, "url(")
		if i < 0 {
			return false
		}
		rest = rest[i+4:]
		arg := strings.TrimLeft(rest, " \t\r\n\f'\"")
		if !strings.HasPrefix(arg, "#") {
			return true
		}
	}
}

// blockEnd returns the index just past the close tag matching the start tag
// st, counting nested elements of the same name. ok is false when the block
// is never closed.
func blockEnd(s string, st startTag, name string) (int, bool) {
	lower := strings.ToLower(s)
	depth := 1
	pos := st.end
	for pos < len(lower) {
		next := strings.IndexByte(lower[pos:], '<')
		if next < 0 {
			return 0, false
		}
		pos += next
		if strings.HasPrefix(lower[pos:], "</"+name) && tagBoundary(lower, pos+2+len(name)) {
			gt := strings.IndexByte(lower[pos:], '>')
			if gt < 0 {
				return 0, false
			}
			depth--
			pos += gt + 1
			if depth == 0 {
				return pos, true
			}
			continue
		}
		if !rawTextElements[name] && strings.HasPrefix(lower[pos:], "<"+name) && tagBoundary(lower, pos+1+len(name)) {
			if inner, ok := parseStartTag(s, pos); ok {
				if !inner.selfClosing {
					depth++
				}
				pos = inner.end
				continue
			}
			return 0, false
		}
		pos++
	}
	return 0, false
}

// tagBoundary reports whether position i in s ends a tag name.
func tagBoundary(s string, i int) bool {
	return i >= len(s) || isSVGSpace(s[i]) || s[i] == '>' || s[i] == '/'
}

func isSVGAlpha(b byte) bool {
	return (b >= 'a' && b <= 'z') || (b >= 'A' && b <= 'Z')
}

// isSVGSpace reports whether b is HTML whitespace.
func isSVGSpace(b byte) bool {
	return b == ' ' || b == '\t' || b == '\n' || b == '\r' || b == '\f'
}

type svgAttr struct {
	name   string
	value  string
	hasVal bool
	quote  byte // 0 for an unquoted source value
}

type startTag struct {
	name        string
	attrs       []svgAttr
	selfClosing bool
	end         int // index just past the closing '>'
}

// parseStartTag tokenizes the start tag at s[i:] (s[i] == '<' followed by an
// ASCII letter) following the HTML tokenizer rules: attribute values end at
// the matching quote, or for unquoted values at whitespace or '>', so a
// trailing '/' is only a self-closing marker when it is not part of a value.
func parseStartTag(s string, i int) (startTag, bool) {
	var st startTag
	j := i + 1
	for j < len(s) && !isSVGSpace(s[j]) && s[j] != '/' && s[j] != '>' {
		j++
	}
	st.name = s[i+1 : j]
	for {
		slash := false
		for j < len(s) && (isSVGSpace(s[j]) || s[j] == '/') {
			slash = s[j] == '/'
			j++
		}
		if j >= len(s) {
			return st, false
		}
		if s[j] == '>' {
			st.selfClosing = slash
			st.end = j + 1
			return st, true
		}
		ns := j
		if s[j] == '=' {
			j++
		}
		for j < len(s) && !isSVGSpace(s[j]) && s[j] != '/' && s[j] != '>' && s[j] != '=' {
			j++
		}
		at := svgAttr{name: s[ns:j]}
		k := j
		for k < len(s) && isSVGSpace(s[k]) {
			k++
		}
		if k < len(s) && s[k] == '=' {
			k++
			for k < len(s) && isSVGSpace(s[k]) {
				k++
			}
			if k >= len(s) {
				return st, false
			}
			at.hasVal = true
			switch q := s[k]; q {
			case '"', '\'':
				e := strings.IndexByte(s[k+1:], q)
				if e < 0 {
					return st, false
				}
				at.quote = q
				at.value = s[k+1 : k+1+e]
				j = k + 2 + e
			case '>':
				j = k
			default:
				vs := k
				for k < len(s) && !isSVGSpace(s[k]) && s[k] != '>' {
					k++
				}
				at.value = s[vs:k]
				j = k
			}
		}
		st.attrs = append(st.attrs, at)
	}
}

// sanitized rebuilds the tag, dropping event handler attributes (on*) and
// href/src/action attributes whose value resolves to an executable or data:
// URL. Attribute values are always quoted when possible and a self-closing
// slash is emitted as a separate " />" so it can never fuse with a value.
func (st startTag) sanitized() string {
	var out strings.Builder
	out.WriteByte('<')
	out.WriteString(st.name)
	for _, a := range st.attrs {
		name := strings.ToLower(a.name)
		switch {
		case strings.HasPrefix(name, "on"):
			continue // event handler
		case name == "style" && unsafeCSS(a.value):
			continue // style that fetches external resources
		case (name == "href" || name == "xlink:href" || name == "src" || name == "action") && dangerousURL(a.value):
			continue
		}
		out.WriteByte(' ')
		out.WriteString(a.name)
		if !a.hasVal {
			continue
		}
		q := a.quote
		if q == 0 {
			switch {
			case !strings.Contains(a.value, `"`):
				q = '"'
			case !strings.Contains(a.value, "'"):
				q = '\''
			}
		}
		out.WriteByte('=')
		if q == 0 {
			out.WriteString(a.value)
			continue
		}
		out.WriteByte(q)
		out.WriteString(a.value)
		out.WriteByte(q)
	}
	if st.selfClosing {
		out.WriteString(" />")
	} else {
		out.WriteByte('>')
	}
	return out.String()
}

// dangerousURL reports whether a raw attribute value is a javascript: or data:
// URL. The value is HTML-unescaped (browsers decode entities in attribute
// values before resolving the URL) and scheme-checked.
func dangerousURL(val string) bool {
	val = html.UnescapeString(val)
	val = strings.ToLower(strings.TrimSpace(val))
	return strings.HasPrefix(val, "javascript:") || strings.HasPrefix(val, "data:")
}

// GetIconContent is the legacy wrapper returning only the sanitized inner SVG
// markup. Prefer ResolveIcon when the caller needs the source viewBox.
func GetIconContent(rootDirs string, fullName string) (string, error) {
	ic, err := ResolveIcon(rootDirs, fullName)
	return ic.Inner, err
}
