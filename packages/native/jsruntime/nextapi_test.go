package jsruntime

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

// A default-export handler(req, res) gets the Next.js Pages Router request
// fields and response helpers.
func TestLegacyHandlerNextHelpers(t *testing.T) {
	apiDir := filepath.Join(t.TempDir(), "api")
	if err := os.MkdirAll(filepath.Join(apiDir, "items"), 0o755); err != nil {
		t.Fatal(err)
	}
	route := `var __krate_route = { default: function (req, res) {
  if (req.query.go) return res.redirect(308, '/to');
  res.setHeader('X-Custom', 'v').status(201).json({ query: req.query, cookies: req.cookies, body: req.body });
} };`
	_ = os.WriteFile(filepath.Join(apiDir, "items", "[id].js"), []byte(route), 0o644)
	rt := NewAPIRouteRuntime(apiDir)

	res := rt.Execute(APIRequest{
		Method: "POST", Path: "/api/items/42", URL: "http://localhost/api/items/42?y=2&y=3",
		Headers: map[string][]string{"Cookie": {"a=1; b=x%20y"}, "Content-Type": {"application/json"}},
		Body:    []byte(`{"email":"a@b.co"}`),
	})
	if res.Status != 201 {
		t.Fatalf("status %d: %s", res.Status, res.Body)
	}
	var got map[string]any
	if err := json.Unmarshal(res.Body, &got); err != nil {
		t.Fatalf("%v: %s", err, res.Body)
	}
	want := map[string]any{
		"query":   map[string]any{"id": "42", "y": []any{"2", "3"}},
		"cookies": map[string]any{"a": "1", "b": "x y"},
		"body":    map[string]any{"email": "a@b.co"},
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}

	res = rt.Execute(APIRequest{Method: "GET", Path: "/api/items/1", URL: "http://localhost/api/items/1?go=1"})
	loc := res.Headers["location"]
	if loc == nil {
		loc = res.Headers["Location"]
	}
	if res.Status != 308 || len(loc) != 1 || loc[0] != "/to" {
		t.Errorf("redirect: %d %v", res.Status, res.Headers)
	}
}
