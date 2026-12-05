package gostep

import (
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
)

// version is a Go version in the ordering the go command uses:
// 1.21 (a language version) < 1.21rc1 < 1.21.0 < 1.21.1.
type version struct {
	major, minor int
	stage        int // 0 language version, 1 prerelease, 2 release
	pre          int // prerelease rank: alpha < beta < rc
	preN, patch  int
}

var verRe = regexp.MustCompile(`^(?:go)?(\d+)\.(\d+)(?:\.(\d+)|(alpha|beta|rc)(\d+))?`)

// parseVersion parses "go1.26.1", "1.26", "1.26rc1". It reports false for
// anything else, such as a devel build.
func parseVersion(s string) (version, bool) {
	m := verRe.FindStringSubmatch(strings.TrimSpace(s))
	if m == nil {
		return version{}, false
	}
	v := version{}
	v.major, _ = strconv.Atoi(m[1])
	v.minor, _ = strconv.Atoi(m[2])
	switch {
	case m[3] != "":
		v.stage = 2
		v.patch, _ = strconv.Atoi(m[3])
	case m[4] != "":
		v.stage = 1
		v.pre = map[string]int{"alpha": 1, "beta": 2, "rc": 3}[m[4]]
		v.preN, _ = strconv.Atoi(m[5])
	}
	return v, true
}

func cmpInt(a, b int) int {
	switch {
	case a < b:
		return -1
	case a > b:
		return 1
	}
	return 0
}

func (a version) cmp(b version) int {
	for _, c := range []int{
		cmpInt(a.major, b.major), cmpInt(a.minor, b.minor), cmpInt(a.stage, b.stage),
		cmpInt(a.pre, b.pre), cmpInt(a.preN, b.preN), cmpInt(a.patch, b.patch),
	} {
		if c != 0 {
			return c
		}
	}
	return 0
}

// Compare orders two Go versions; it reports false when either is not a
// version.
func Compare(a, b string) (int, bool) {
	va, ok1 := parseVersion(a)
	vb, ok2 := parseVersion(b)
	if !ok1 || !ok2 {
		return 0, false
	}
	return va.cmp(vb), true
}

// ModVersions returns the `go` and `toolchain` directives of a go.mod, with
// any "go" prefix of the toolchain name removed. Missing ones are "".
func ModVersions(gomod string) (goLine, toolchain string) {
	for _, line := range strings.Split(gomod, "\n") {
		if i := strings.Index(line, "//"); i >= 0 {
			line = line[:i]
		}
		f := strings.Fields(line)
		if len(f) != 2 {
			continue
		}
		switch f[0] {
		case "go":
			goLine = f[1]
		case "toolchain":
			toolchain = strings.TrimPrefix(f[1], "go")
		}
	}
	return
}

// ToolchainInput is what decides whether the go command will download a
// toolchain.
type ToolchainInput struct {
	GoMod     string // contents of the app's go.mod
	Local     string // GOVERSION of the installed Go
	Setting   string // effective GOTOOLCHAIN; "" means auto
	GOOS      string
	GOARCH    string
	ModCache  string // GOMODCACHE
	statCache func(string) bool
}

// ToolchainResult says which toolchain the go command will run.
type ToolchainResult struct {
	// Needed is true when another toolchain than the installed one is
	// selected.
	Needed bool
	// Version is that toolchain, without the "go" prefix. It has no patch
	// part when go.mod names a bare language version.
	Version string
	// Cached is true when the toolchain is already in the module cache.
	Cached bool
}

// Toolchain works out which toolchain the go command picks for the module,
// following the GOTOOLCHAIN rules (local, auto, <name>, <name>+auto, path).
func Toolchain(in ToolchainInput) ToolchainResult {
	local, ok := parseVersion(in.Local)
	if !ok || strings.HasPrefix(strings.TrimSpace(in.Local), "devel") {
		return ToolchainResult{}
	}
	setting := strings.TrimSpace(in.Setting)
	if setting == "" {
		setting = "auto"
	}
	var minimum string
	switch {
	case setting == "local" || setting == "path" || strings.HasPrefix(setting, "path+"):
		return ToolchainResult{}
	case setting == "auto":
	case strings.HasSuffix(setting, "+auto"):
		minimum = strings.TrimPrefix(strings.TrimSuffix(setting, "+auto"), "go")
	default:
		// A fixed toolchain name: used whatever go.mod says.
		want := strings.TrimPrefix(setting, "go")
		w, ok := parseVersion(want)
		if !ok || w.cmp(local) == 0 {
			return ToolchainResult{}
		}
		return finish(in, want)
	}
	goLine, tc := ModVersions(in.GoMod)
	need := ""
	for _, cand := range []string{minimum, goLine, tc} {
		if cand == "" {
			continue
		}
		cv, ok := parseVersion(cand)
		if !ok {
			continue
		}
		if need == "" {
			need = cand
			continue
		}
		if nv, _ := parseVersion(need); cv.cmp(nv) > 0 {
			need = cand
		}
	}
	if need == "" {
		return ToolchainResult{}
	}
	nv, _ := parseVersion(need)
	if local.cmp(nv) >= 0 {
		return ToolchainResult{}
	}
	return finish(in, need)
}

func finish(in ToolchainInput, ver string) ToolchainResult {
	r := ToolchainResult{Needed: true, Version: ver}
	if v, _ := parseVersion(ver); v.stage == 0 {
		return r
	}
	r.Cached = in.toolchainCached(ver)
	return r
}

// toolchainDir is where the go command unpacks a downloaded toolchain.
func toolchainDir(modCache, ver, goos, goarch string) string {
	return filepath.Join(modCache, "golang.org", "toolchain@v0.0.1-go"+ver+"."+goos+"-"+goarch)
}

func (in ToolchainInput) toolchainCached(ver string) bool {
	if in.ModCache == "" {
		return false
	}
	dir := toolchainDir(in.ModCache, ver, in.GOOS, in.GOARCH)
	if in.statCache != nil {
		return in.statCache(dir)
	}
	st, err := os.Stat(dir)
	return err == nil && st.IsDir()
}
