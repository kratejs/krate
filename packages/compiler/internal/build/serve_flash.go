package build

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"os"
	"path"
	"regexp"
	"sort"
	"strconv"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/escape"
)

// flashCookie is the cookie the action endpoint sets after a native form post
// that returned state (see action_sidecar.go). It is HttpOnly and its value is
// sealed (flashSealPrefix), so page scripts never see the returned state: only
// the server reads the cookie, and the page it renders carries the state.
const flashCookie = "krate_flash"

// flashClearCookie expires the flash cookie once a page has consumed it.
const flashClearCookie = flashCookie + "=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"

type flashPayload struct {
	A string          `json:"a"`
	R json.RawMessage `json:"r"`
}

// requestFlash returns the decoded flash cookie of a request: the payload as
// base64url JSON (what the page carries for the hydrated form) and decoded.
func requestFlash(r *http.Request) (string, flashPayload, bool) {
	c, err := r.Cookie(flashCookie)
	if err != nil || c.Value == "" {
		return "", flashPayload{}, false
	}
	secret, _ := r.Context().Value(flashSecretKey{}).(string)
	raw, ok := openFlash(secret, c.Value)
	if !ok {
		return "", flashPayload{}, false
	}
	var p flashPayload
	if json.Unmarshal(raw, &p) != nil || p.A == "" {
		return "", flashPayload{}, false
	}
	return base64.RawURLEncoding.EncodeToString(raw), p, true
}

// flashSecretKey holds, in a request context, the secret the action sidecar of
// the server the request reached signs flash cookies with ("" accepts unsigned
// cookies: tests and a sidecar run on its own).
type flashSecretKey struct{}

// withFlashSecret gives the requests of a server its flash signing secret.
func withFlashSecret(secret string, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		next.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), flashSecretKey{}, secret)))
	})
}

// flashSecretEnv names the variable that sets the flash signing key, shared by
// every instance of a deployment (the portable handler reads the same one).
const flashSecretEnv = "KRATE_FLASH_SECRET"

// flashSecretFor is the key flash cookies are signed with: KRATE_FLASH_SECRET
// when set, else the per-process internal secret.
func flashSecretFor(internal string) string {
	if v := os.Getenv(flashSecretEnv); v != "" {
		return v
	}
	return internal
}

// flashSealPrefix marks a sealed flash cookie value: "f1." followed by
// base64url(iv || ciphertext || tag), AES-256-GCM with a 12 byte random iv and
// "krate-flash" as associated data, under the key SHA-256("krate-flash-seal\0" +
// secret). The Node sidecar, this host and the portable handler (handler-html.ts)
// share the format, so any instance holding the same secret reads a cookie
// another wrote, and a cookie planted by another origin does not open.
const flashSealPrefix = "f1."

const flashSealAAD = "krate-flash"

func flashSealKey(secret string) []byte {
	sum := sha256.Sum256([]byte("krate-flash-seal\x00" + secret))
	return sum[:]
}

func flashGCM(secret string) (cipher.AEAD, error) {
	block, err := aes.NewCipher(flashSealKey(secret))
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(block)
}

// sealFlashValue seals the flash JSON into a cookie value (see flashSealPrefix).
func sealFlashValue(secret string, plain []byte, iv []byte) (string, error) {
	gcm, err := flashGCM(secret)
	if err != nil {
		return "", err
	}
	out := gcm.Seal(append([]byte{}, iv...), iv, plain, []byte(flashSealAAD))
	return flashSealPrefix + base64.RawURLEncoding.EncodeToString(out), nil
}

// openFlash returns the JSON of a flash cookie value. When a secret is
// configured the value must be sealed under it: an unsealed, forged or
// foreign-key value (a sibling subdomain can set cookies for this host) is
// ignored rather than shown. Without a secret (tests, a sidecar run on its own)
// the value is plain base64url JSON.
func openFlash(secret, value string) ([]byte, bool) {
	if secret == "" {
		raw, err := base64.RawURLEncoding.DecodeString(strings.TrimRight(value, "="))
		return raw, err == nil
	}
	body, ok := strings.CutPrefix(value, flashSealPrefix)
	if !ok {
		return nil, false
	}
	buf, err := base64.RawURLEncoding.DecodeString(body)
	if err != nil {
		return nil, false
	}
	gcm, err := flashGCM(secret)
	if err != nil || len(buf) < gcm.NonceSize()+gcm.Overhead() {
		return nil, false
	}
	plain, err := gcm.Open(nil, buf[:gcm.NonceSize()], buf[gcm.NonceSize():], []byte(flashSealAAD))
	if err != nil {
		return nil, false
	}
	return plain, true
}

// hasFlashCookie reports a page request that carries flash state, which must
// not be answered from a build-time snapshot.
func hasFlashCookie(r *http.Request) bool {
	_, _, ok := requestFlash(r)
	return ok
}

// flashSecretKeyRe matches the keys of returned state whose value is a secret
// (a login action that echoes the typed fields back): they never become notice
// text. The hydrated form still starts from the whole state.
var flashSecretKeyRe = regexp.MustCompile(`(?i)password|passwd|passphrase|passcode|^pass$|pwd|secret|token|cvc|cvv|^otp$|api[-_]?key`)

// flashMessages extracts the human-readable strings of an action's returned
// state: a string, or the string values of an object (error, message,
// errors: {field: text}, lists of strings) in a stable order.
func flashMessages(raw json.RawMessage) []string {
	var v any
	if json.Unmarshal(raw, &v) != nil {
		return nil
	}
	var out []string
	var walk func(v any, depth int)
	walk = func(v any, depth int) {
		if depth > 3 {
			return
		}
		switch t := v.(type) {
		case string:
			if s := strings.TrimSpace(t); s != "" {
				out = append(out, s)
			}
		case []any:
			for _, x := range t {
				walk(x, depth+1)
			}
		case map[string]any:
			keys := make([]string, 0, len(t))
			for k := range t {
				keys = append(keys, k)
			}
			sort.Strings(keys)
			for _, k := range keys {
				if flashSecretKeyRe.MatchString(k) {
					continue
				}
				switch t[k].(type) {
				case string, []any, map[string]any:
					walk(t[k], depth+1)
				}
			}
		}
	}
	walk(v, 0)
	return out
}

type bufferedResponse struct {
	h      http.Header
	status int
	body   bytes.Buffer
}

func (b *bufferedResponse) Header() http.Header { return b.h }
func (b *bufferedResponse) WriteHeader(code int) {
	if b.status == 0 {
		b.status = code
	}
}
func (b *bufferedResponse) Write(p []byte) (int, error) {
	if b.status == 0 {
		b.status = http.StatusOK
	}
	return b.body.Write(p)
}
func (b *bufferedResponse) Flush() {}

// flashNoticeMiddleware serves no-JS form feedback. After a native form post
// the action endpoint redirects back with the returned state in a krate_flash
// cookie; pages are pre-rendered, so a browser that never runs the script
// would otherwise not see it. For a page request carrying a flash cookie, the
// strings of that state are rendered into a notice at the top of the form that
// posts to the action, and the cookie is cleared (single use). The notice
// carries the payload in data-krate-flash so the hydrated form can still
// start from it and remove the notice.
func flashNoticeMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet || (path.Ext(r.URL.Path) != "" && !isHTMLDocRequest(r.URL.Path)) {
			next.ServeHTTP(w, r)
			return
		}
		raw, payload, ok := requestFlash(r)
		if !ok {
			next.ServeHTTP(w, r)
			return
		}
		// The page is rendered fresh with the notice, so a cached copy must not
		// be answered with 304 or a partial range.
		r = r.Clone(r.Context())
		for _, h := range []string{"If-None-Match", "If-Modified-Since", "If-Match", "If-Unmodified-Since", "If-Range", "Range"} {
			r.Header.Del(h)
		}
		buf := &bufferedResponse{h: http.Header{}}
		next.ServeHTTP(buf, r)
		body := buf.body.Bytes()
		if buf.status == 0 {
			buf.status = http.StatusOK
		}
		if buf.status == http.StatusOK && strings.HasPrefix(buf.h.Get("Content-Type"), "text/html") && buf.h.Get("Content-Encoding") == "" {
			if injected, ok := injectFlashNotice(body, raw, payload); ok {
				body = injected
				buf.h.Set("Cache-Control", "no-store")
				buf.h.Del("Etag")
				buf.h.Del("Last-Modified")
				buf.h.Add("Set-Cookie", flashClearCookie)
			}
		}
		for k, v := range buf.h {
			w.Header()[k] = v
		}
		w.Header().Set("Content-Length", strconv.Itoa(len(body)))
		w.WriteHeader(buf.status)
		_, _ = w.Write(body)
	})
}

// flashFormRe matches an opening <form> whose action posts to a Krate server
// action; group 1 is the action id.
var flashFormRe = regexp.MustCompile(`(?is)<form\b[^>]*?\baction\s*=\s*["']?[^"'\s>]*/__krate/action/([^"'\s>?#&/]*)[^>]*>`)

// injectFlashNotice puts the flash state into the page: a notice after the
// opening tag of the form whose action produced it, or, when the page has no
// such form or the state has no text to show, a hidden carrier element at the
// end of the body. Either holds the payload in data-krate-flash, which the
// hydrated form starts from; the browser never reads the (HttpOnly) cookie. It
// reports false only for a page that cannot hold either.
func injectFlashNotice(page []byte, cookieValue string, p flashPayload) ([]byte, bool) {
	msgs := flashMessages(p.R)
	// One compiled pattern for every action id (the id comes from a cookie, so
	// it must not be compiled into a pattern per request).
	var loc []int
	if len(msgs) > 0 {
		for _, m := range flashFormRe.FindAllSubmatchIndex(page, -1) {
			if string(page[m[2]:m[3]]) == p.A {
				loc = m[:2]
				break
			}
		}
	}
	if loc == nil {
		end := bytes.LastIndex(bytes.ToLower(page), []byte("</body"))
		if end < 0 {
			return nil, false
		}
		var c strings.Builder
		c.WriteString(`<template data-krate-action="`)
		c.WriteString(escape.HTMLAttr(p.A))
		c.WriteString(`" data-krate-flash="`)
		c.WriteString(escape.HTMLAttr(cookieValue))
		c.WriteString(`"></template>`)
		out := make([]byte, 0, len(page)+c.Len())
		out = append(out, page[:end]...)
		out = append(out, c.String()...)
		out = append(out, page[end:]...)
		return out, true
	}
	var n strings.Builder
	n.WriteString(`<div class="krate-flash" role="alert" data-krate-action="`)
	n.WriteString(escape.HTMLAttr(p.A))
	n.WriteString(`" data-krate-flash="`)
	n.WriteString(escape.HTMLAttr(cookieValue))
	n.WriteString(`">`)
	for _, m := range msgs {
		n.WriteString("<p>")
		n.WriteString(escape.HTML(m))
		n.WriteString("</p>")
	}
	n.WriteString("</div>")
	out := make([]byte, 0, len(page)+n.Len())
	out = append(out, page[:loc[1]]...)
	out = append(out, n.String()...)
	out = append(out, page[loc[1]:]...)
	return out, true
}
