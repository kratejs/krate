package build

import (
	"reflect"
	"testing"
)

func TestExtractEarlyHints(t *testing.T) {
	shell := `<!doctype html><html><head>` +
		`<link rel="stylesheet" href="/assets/app.abc.css">` +
		`<link href="/assets/theme.def.css" rel="stylesheet">` +
		`<link rel="stylesheet" href="/assets/app.abc.css">` +
		`<link rel="stylesheet" href="https://cdn.example.com/ext.css">` +
		`<link rel="stylesheet" href="//cdn.example.com/proto.css">` +
		`<script type="module" src="/chunks/runtime.12345678.js"></script>` +
		`<script type="module" src="/chunks/other.12345678.js"></script>` +
		`</head><body></body></html>`

	got := extractEarlyHints(shell)
	want := []string{
		"</assets/app.abc.css>; rel=preload; as=style",
		"</assets/theme.def.css>; rel=preload; as=style",
		"</chunks/runtime.12345678.js>; rel=preload; as=script",
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("extractEarlyHints mismatch:\ngot:  %#v\nwant: %#v", got, want)
	}
}

func TestKeptLayoutSkipSet(t *testing.T) {
	shell := `<html><body>` +
		`<!--region:hdr-->header-fb<!--/region:hdr-->` +
		`<!--kl:root-->` +
		`<!--region:nav-->nav-fb<!--/region:nav-->` +
		`<!--kl:docs-->` +
		`<!--region:body-->body-fb<!--/region:body-->` +
		`<!--/kl:docs-->` +
		`<!--/kl:root-->` +
		`<!--ks:modal-->` +
		`<!--region:modal-->modal-fb<!--/region:modal-->` +
		`<!--/ks:modal-->` +
		`</body></html>`

	parsed := parseRegionShell(shell)
	if !parsed.ok {
		t.Fatalf("expected valid region shell")
	}

	skip := keptLayoutSkipSet(shell, parsed.all, "root, docs")
	if !skip["hdr"] {
		t.Errorf("expected hdr outside kept layout to be skipped")
	}
	if !skip["nav"] {
		t.Errorf("expected nav outside deepest kept layout (docs) to be skipped")
	}
	if skip["body"] {
		t.Errorf("expected body inside kept layout (docs) not to be skipped")
	}
	if skip["modal"] {
		t.Errorf("expected modal inside parallel-route slot not to be skipped")
	}

	if got := keptLayoutSkipSet(shell, parsed.all, ""); got != nil {
		t.Errorf("expected nil skip set when header is empty, got %#v", got)
	}
}

func TestIslandCSSSinkMergeFrom(t *testing.T) {
	src := &islandCSSSink{}
	src.add("/a.css")
	src.add("/b.css")
	src.addAsset("/logo.png", "/assets/logo.123.png")
	src.addClasses(map[string]string{"btn": "btn_x active_y"})

	dst := &islandCSSSink{}
	dst.add("/a.css")
	dst.mergeFrom(src)

	if want := []string{"/a.css", "/b.css"}; !reflect.DeepEqual(dst.files, want) {
		t.Fatalf("files = %#v, want %#v", dst.files, want)
	}
	if dst.assets["/logo.png"] != "/assets/logo.123.png" {
		t.Fatalf("assets = %#v", dst.assets)
	}
	if !dst.classes["btn_x"] || !dst.classes["active_y"] {
		t.Fatalf("classes = %#v", dst.classes)
	}
}
