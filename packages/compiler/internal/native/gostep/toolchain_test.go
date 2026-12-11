package gostep

import "testing"

func TestToolchain(t *testing.T) {
	cached := func(string) bool { return true }
	notCached := func(string) bool { return false }
	cases := []struct {
		name    string
		gomod   string
		local   string
		setting string
		stat    func(string) bool
		want    ToolchainResult
	}{
		{"local is newer", "module a\n\ngo 1.25\n", "go1.26.1", "", notCached, ToolchainResult{}},
		{"local equal", "module a\n\ngo 1.26.1\n", "go1.26.1", "", notCached, ToolchainResult{}},
		{"go line newer", "module a\n\ngo 1.26.1\n", "go1.24.3", "", notCached, ToolchainResult{Needed: true, Version: "1.26.1"}},
		{"go line newer cached", "module a\n\ngo 1.26.1\n", "go1.24.3", "auto", cached, ToolchainResult{Needed: true, Version: "1.26.1", Cached: true}},
		{"toolchain line wins", "module a\n\ngo 1.24\ntoolchain go1.26.1\n", "go1.25.0", "", notCached, ToolchainResult{Needed: true, Version: "1.26.1"}},
		{"toolchain line older than go line", "module a\n\ngo 1.26.1\ntoolchain go1.24.0\n", "go1.25.0", "", notCached, ToolchainResult{Needed: true, Version: "1.26.1"}},
		{"toolchain line satisfied", "module a\n\ngo 1.24\ntoolchain go1.25.0\n", "go1.25.2", "", notCached, ToolchainResult{}},
		{"language version only", "module a\n\ngo 1.27\n", "go1.26.1", "", notCached, ToolchainResult{Needed: true, Version: "1.27"}},
		{"language version satisfied by patch", "module a\n\ngo 1.26\n", "go1.26.1", "", notCached, ToolchainResult{}},
		{"prerelease is below release", "module a\n\ngo 1.26.0\n", "go1.26rc1", "", notCached, ToolchainResult{Needed: true, Version: "1.26.0"}},
		{"GOTOOLCHAIN=local never downloads", "module a\n\ngo 1.26.1\n", "go1.24.3", "local", notCached, ToolchainResult{}},
		{"GOTOOLCHAIN=path never downloads", "module a\n\ngo 1.26.1\n", "go1.24.3", "path", notCached, ToolchainResult{}},
		{"GOTOOLCHAIN fixed name", "module a\n\ngo 1.20\n", "go1.24.3", "go1.26.1", notCached, ToolchainResult{Needed: true, Version: "1.26.1"}},
		{"GOTOOLCHAIN fixed name equals local", "module a\n\ngo 1.20\n", "go1.26.1", "go1.26.1", notCached, ToolchainResult{}},
		{"GOTOOLCHAIN name+auto raises minimum", "module a\n\ngo 1.20\n", "go1.24.3", "go1.26.1+auto", notCached, ToolchainResult{Needed: true, Version: "1.26.1"}},
		{"GOTOOLCHAIN name+auto, local newer", "module a\n\ngo 1.20\n", "go1.27.0", "go1.26.1+auto", notCached, ToolchainResult{}},
		{"devel local", "module a\n\ngo 1.99\n", "devel go1.99-abc Mon", "", notCached, ToolchainResult{}},
		{"local with suffix", "module a\n\ngo 1.26.1\n", "go1.26.1 X:nocoverageredesign", "", notCached, ToolchainResult{}},
		{"no go line", "module a\n", "go1.24.3", "", notCached, ToolchainResult{}},
		{"comment ignored", "module a\n\ngo 1.24 // go 1.30\n", "go1.24.3", "", notCached, ToolchainResult{}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := Toolchain(ToolchainInput{GoMod: tc.gomod, Local: tc.local, Setting: tc.setting,
				GOOS: "linux", GOARCH: "amd64", ModCache: "/mc", statCache: tc.stat})
			if got != tc.want {
				t.Errorf("got %+v, want %+v", got, tc.want)
			}
		})
	}
}

func TestToolchainDir(t *testing.T) {
	got := toolchainDir("/mc", "1.26.1", "windows", "amd64")
	want := "/mc/golang.org/toolchain@v0.0.1-go1.26.1.windows-amd64"
	if filepathToSlash(got) != want {
		t.Errorf("got %q, want %q", got, want)
	}
}

func TestCompare(t *testing.T) {
	for _, c := range []struct {
		a, b string
		want int
	}{
		{"1.21", "1.21rc1", -1}, {"1.21rc1", "1.21.0", -1}, {"1.21.0", "1.21.1", -1},
		{"go1.26.1", "1.26.1", 0}, {"1.9", "1.10", -1}, {"1.21beta1", "1.21rc1", -1},
	} {
		got, ok := Compare(c.a, c.b)
		if !ok || got != c.want {
			t.Errorf("Compare(%q, %q) = %d, %v; want %d", c.a, c.b, got, ok, c.want)
		}
	}
	if _, ok := Compare("devel", "1.21"); ok {
		t.Error("devel should not parse")
	}
}

func TestModVersions(t *testing.T) {
	g, tc := ModVersions("module a\n\ngo 1.24.0\n\ntoolchain go1.26.1 // pinned\n")
	if g != "1.24.0" || tc != "1.26.1" {
		t.Errorf("got %q %q", g, tc)
	}
}

func TestRequiredVersion(t *testing.T) {
	mod := "module a\n\nrequire (\n\tgithub.com/x/y v1.2.3\n\tgithub.com/p/q v0.1.0 // indirect\n)\n\nreplace github.com/p/q => ../q\n"
	if v, r := RequiredVersion(mod, "github.com/x/y"); v != "v1.2.3" || r {
		t.Errorf("x/y: %q %v", v, r)
	}
	if v, r := RequiredVersion(mod, "github.com/p/q"); v != "v0.1.0" || !r {
		t.Errorf("p/q: %q %v", v, r)
	}
	if v, _ := RequiredVersion("module a\nrequire github.com/x/y v1.0.0\n", "github.com/x/y"); v != "v1.0.0" {
		t.Errorf("single-line require: %q", v)
	}
}

func TestGoEnvFileValue(t *testing.T) {
	if got := GoEnvFileValue("GOFLAGS=-v\nGOTOOLCHAIN=go1.26.1+auto\n", "GOTOOLCHAIN"); got != "go1.26.1+auto" {
		t.Errorf("got %q", got)
	}
}
