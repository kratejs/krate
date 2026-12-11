package shell

import (
	"strings"
	"testing"
	"testing/fstest"
)

func TestManifestIcon(t *testing.T) {
	for _, bad := range []string{"../icon.png", "/etc/icon.png", "a/../../icon.png"} {
		if _, err := ParseManifest([]byte(`{"appId":"com.acme.app","icon":"`+bad+`"}`), "app.json"); err == nil || !strings.Contains(err.Error(), "icon") {
			t.Errorf("icon %q: want an error naming icon, got %v", bad, err)
		}
	}

	png := pngSignature + "rest"
	fsys := fstest.MapFS{
		"icon.png":     {Data: []byte(png)},
		"assets/x.png": {Data: []byte("GIF89a")},
		"big.png":      {Data: []byte(pngSignature + strings.Repeat("x", maxIconBytes))},
	}

	m, err := ParseManifest([]byte(`{"appId":"com.acme.app"}`), "app.json")
	if err != nil {
		t.Fatal(err)
	}
	if b, err := m.ReadIcon(fsys); b != nil || err != nil {
		t.Fatalf("no icon: got %d bytes, %v", len(b), err)
	}

	m, err = ParseManifest([]byte(`{"appId":"com.acme.app","icon":"icon.png"}`), "app.json")
	if err != nil {
		t.Fatal(err)
	}
	if b, err := m.ReadIcon(fsys); err != nil || string(b) != png {
		t.Fatalf("icon.png: got %q, %v", b, err)
	}

	for name, want := range map[string]string{
		"assets/x.png": "not a PNG",
		"big.png":      "larger than",
		"missing.png":  "icon:",
	} {
		m.Icon = name
		if b, err := m.ReadIcon(fsys); b != nil || err == nil || !strings.Contains(err.Error(), want) {
			t.Errorf("%s: want error containing %q, got %d bytes, %v", name, want, len(b), err)
		}
	}
}
