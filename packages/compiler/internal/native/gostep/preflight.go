package gostep

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"unicode"
)

// Failure kinds of Preflight.
const (
	KindMissingGo = "missing-go"
	KindToolchain = "toolchain"
	KindModules   = "modules"
)

// Failure is a Preflight step that did not complete. The caller turns it
// into a diagnostic.
type Failure struct {
	Kind    string
	Msg     string
	Command string // the failing command line, when one ran
	Output  string // its output
	Version string // the toolchain, for KindToolchain
}

// Options configures Preflight.
type Options struct {
	Root string
	// Env is the environment for go commands run in Root.
	Env []string
	// ModulePath is a module the build needs; when go.mod requires it and
	// it is not in the module cache, the modules are downloaded up front.
	ModulePath string
}

// Preflight finds the slow first-run cases cheaply and runs them as visible
// steps before the first real go command: a missing Go, a toolchain the go
// command has to download, and modules that are not in the cache yet. A
// warm machine pays for two quick `go env` calls at most.
func Preflight(o Options) *Failure {
	goBin, err := exec.LookPath("go")
	if err != nil {
		return &Failure{Kind: KindMissingGo, Msg: err.Error()}
	}
	data, err := os.ReadFile(filepath.Join(o.Root, "go.mod"))
	if err != nil {
		return nil // the build reports a missing go.mod itself
	}
	gomod := string(data)

	info, ok := probe(goBin, o)
	if !ok {
		return nil
	}
	tc := Toolchain(ToolchainInput{
		GoMod: gomod, Local: info.GOVERSION, Setting: toolchainSetting(o.Env, info.GOENV),
		GOOS: info.GOOS, GOARCH: info.GOARCH, ModCache: info.GOMODCACHE,
	})
	if tc.Needed && !tc.Cached {
		cmd := exec.Command(goBin, "list", "-m")
		cmd.Dir, cmd.Env = o.Root, o.Env
		out, errb, err := Run(Step{
			Label: "Go toolchain", Note: "Downloading Go " + tc.Version + " (first run only)",
			Doing: "downloading Go " + tc.Version, Count: nil,
		}, cmd)
		if err != nil {
			return &Failure{Kind: KindToolchain, Msg: err.Error(), Command: Command(cmd), Output: strings.TrimSpace(string(out) + string(errb)), Version: tc.Version}
		}
	}

	if o.ModulePath != "" && modulesMissing(gomod, o, info.GOMODCACHE) {
		cmd := exec.Command(goBin, "mod", "download")
		cmd.Dir, cmd.Env = o.Root, o.Env
		out, errb, err := Run(Step{
			Label: "Go modules", Note: "Downloading the app's Go dependencies (first run only)",
			Doing: "downloading Go modules", Unit: "modules", Count: IsDownloadLine,
		}, cmd)
		if err != nil {
			return &Failure{Kind: KindModules, Msg: err.Error(), Command: Command(cmd), Output: strings.TrimSpace(string(out) + string(errb))}
		}
	}
	return nil
}

type goInfo struct {
	GOVERSION, GOMODCACHE, GOENV, GOOS, GOARCH string
}

// probe reads the installed Go's settings with GOTOOLCHAIN=local, so the
// check cannot itself trigger a toolchain download.
func probe(goBin string, o Options) (goInfo, bool) {
	cmd := exec.Command(goBin, "env", "-json", "GOVERSION", "GOMODCACHE", "GOENV", "GOOS", "GOARCH")
	cmd.Dir = o.Root
	cmd.Env = append(append([]string{}, o.Env...), "GOTOOLCHAIN=local")
	out, err := cmd.Output()
	if err != nil {
		return goInfo{}, false
	}
	var in goInfo
	if json.Unmarshal(out, &in) != nil || in.GOVERSION == "" {
		return goInfo{}, false
	}
	return in, true
}

// toolchainSetting is the effective GOTOOLCHAIN: the environment first, then
// the go env file. "" means the default (auto).
func toolchainSetting(env []string, goenvFile string) string {
	for i := len(env) - 1; i >= 0; i-- {
		if v, ok := strings.CutPrefix(env[i], "GOTOOLCHAIN="); ok {
			return v
		}
	}
	if goenvFile == "" || goenvFile == "off" {
		return ""
	}
	data, err := os.ReadFile(goenvFile)
	if err != nil {
		return ""
	}
	return GoEnvFileValue(string(data), "GOTOOLCHAIN")
}

// GoEnvFileValue returns the value of key in the contents of a go env file.
func GoEnvFileValue(data, key string) string {
	val := ""
	for _, line := range strings.Split(data, "\n") {
		if v, ok := strings.CutPrefix(strings.TrimSpace(line), key+"="); ok {
			val = v
		}
	}
	return val
}

// RequiredVersion returns the version of path that go.mod requires, and
// whether a replace directive covers it.
func RequiredVersion(gomod, path string) (ver string, replaced bool) {
	block := ""
	for _, line := range strings.Split(gomod, "\n") {
		if i := strings.Index(line, "//"); i >= 0 {
			line = line[:i]
		}
		f := strings.Fields(line)
		if len(f) == 0 {
			continue
		}
		if f[0] == ")" {
			block = ""
			continue
		}
		if len(f) == 2 && f[1] == "(" {
			block = f[0]
			continue
		}
		if block != "" {
			f = append([]string{block}, f...)
		}
		switch f[0] {
		case "require":
			if len(f) >= 3 && f[1] == path {
				ver = f[2]
			}
		case "replace":
			if len(f) >= 2 && f[1] == path {
				replaced = true
			}
		}
	}
	return
}

// escapeModPath applies the module cache's case encoding (upper case becomes
// "!" and the lower case letter).
func escapeModPath(p string) string {
	var sb strings.Builder
	for _, r := range p {
		if unicode.IsUpper(r) {
			sb.WriteRune('!')
			r = unicode.ToLower(r)
		}
		sb.WriteRune(r)
	}
	return sb.String()
}

// modulesMissing reports whether go.mod requires o.ModulePath at a version
// that is not in the module cache. A replaced or vendored module is never
// missing.
func modulesMissing(gomod string, o Options, modCache string) bool {
	ver, replaced := RequiredVersion(gomod, o.ModulePath)
	if ver == "" || replaced || modCache == "" {
		return false
	}
	if _, err := os.Stat(filepath.Join(o.Root, "vendor", "modules.txt")); err == nil {
		return false
	}
	for _, e := range o.Env {
		if strings.HasPrefix(e, "GOFLAGS=") && strings.Contains(e, "-mod=vendor") {
			return false
		}
	}
	dir := filepath.Join(modCache, filepath.FromSlash(escapeModPath(o.ModulePath))+"@"+ver)
	st, err := os.Stat(dir)
	return err != nil || !st.IsDir()
}
