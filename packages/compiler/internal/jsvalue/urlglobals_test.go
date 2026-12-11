package jsvalue

import "testing"

func TestURLAndURIEncoding(t *testing.T) {
	cases := []struct{ src, want string }{
		{`new URL("/pricing", "https://example.com").toString()`, `'https://example.com/pricing'`},
		{`new URL("https://a.test/x?y=1#z").pathname`, `'/x'`},
		{`new URL("https://a.test/x?y=1").searchParams.get("y")`, `'1'`},
		{`new URL("https://a.test").href`, `'https://a.test/'`},
		{`encodeURIComponent("a b/c&d")`, `'a%20b%2Fc%26d'`},
		{`encodeURI("a b/c?d")`, `'a%20b/c?d'`},
		{`decodeURIComponent("a%20b")`, `'a b'`},
	}
	for _, tc := range cases {
		got := evalSrc(t, tc.src)
		if src, ok := JSSource(got); !ok || src != tc.want {
			t.Errorf("%s = %v (%v), want %s", tc.src, src, ok, tc.want)
		}
	}
	if v := evalSrc(t, `new URL("not a url")`); !v.IsUnknown() {
		t.Errorf("an invalid URL must stay unknown, got %v", v)
	}
}

func TestURLSearchParams(t *testing.T) {
	cases := []struct{ src, want string }{
		{`new URLSearchParams("?q=a+b&tag=x&tag=y").getAll("tag").join(",")`, `'x,y'`},
		{`new URLSearchParams("q=a+b%26c").get("q")`, `'a b&c'`},
		{`new URLSearchParams("").get("q")`, `null`},
		{`new URLSearchParams({ page: 2, q: "a b" }).toString()`, `'page=2&q=a+b'`},
		{`new URLSearchParams([["a", "1"], ["b", "~*"]]).toString()`, `'a=1&b=%7E*'`},
		{`(() => { const p = new URLSearchParams(); p.append("k", "1"); p.append("k", "2"); p.set("k", "3"); p.append("z", ""); return p.toString() + "|" + p.size; })()`, `'k=3&z=|2'`},
		{`(() => { const p = new URLSearchParams("a=1&b=2&a=3"); p.delete("a"); return [p.has("a"), p.has("b"), String(p)].join(); })()`, `'false,true,b=2'`},
		{`(() => { const q = {}; new URLSearchParams("x=1&y=2").forEach((v, k) => { q[k] = v; }); return q.x + q.y; })()`, `'12'`},
		{`new URLSearchParams(new URLSearchParams("a=1")).get("a")`, `'1'`},
		{`new URL("https://a.test/?q=1&q=2").searchParams.getAll("q").length`, `2`},
	}
	for _, tc := range cases {
		got := evalSrc(t, tc.src)
		if src, ok := JSSource(got); !ok || src != tc.want {
			t.Errorf("%s = %v (%v, %s), want %s", tc.src, src, ok, got.Reason(), tc.want)
		}
	}
	if v := evalSrc(t, `URLSearchParams("a=1")`); !v.IsUnknown() {
		t.Errorf("a call without new must stay unknown, got %v", v)
	}
}
