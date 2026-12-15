package config

import "testing"

func TestAPIRouteWorkers(t *testing.T) {
	for _, tc := range []struct {
		file  string
		size  any
		valid bool
	}{
		{"items/[id].js", int64(5), true}, {"stream.js", float64(1), true}, {"../file.js", 2.0, false},
		{"stream.js", 2.5, false}, {"stream.js", 0.0, false}, {"stream.js", 4097.0, false}, {"stream.js", "4", false}, {"index.ts", 4.0, false},
	} {
		c := Default()
		err := applyConfigProp(c, "ssr", map[string]any{"apiRouteWorkers": map[string]any{tc.file: tc.size}})
		if err == nil {
			_, err = c.Validate()
		}
		if (err == nil) != tc.valid || tc.valid && c.SSR.APIRouteWorkers[tc.file] == 0 {
			t.Errorf("%+v: %v, parsed %v", tc, err, c.SSR.APIRouteWorkers)
		}
	}
}
