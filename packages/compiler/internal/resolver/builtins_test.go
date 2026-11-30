package resolver

import "testing"

func TestIsNodeBuiltin(t *testing.T) {
	for spec, want := range map[string]bool{
		"crypto": true, "fs/promises": true, "node:fs": true, "node:test": true, "path": true,
		"test": false, "react": false, "node:": false, "fs/extra": false, "crypto-js": false,
	} {
		if got := IsNodeBuiltin(spec); got != want {
			t.Errorf("IsNodeBuiltin(%q) = %v, want %v", spec, got, want)
		}
	}
}
