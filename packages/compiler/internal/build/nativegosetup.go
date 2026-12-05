package build

import (
	"io"
	"os"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/native/goenv"
	"github.com/kratejs/krate/packages/compiler/internal/native/gostep"
)

// progressWriter sends step output through the build's output writer.
type progressWriter struct{}

func (progressWriter) Write(p []byte) (int, error) {
	progressOutput.mu.Lock()
	defer progressOutput.mu.Unlock()
	return progressOutput.w.Write(p)
}

var _ io.Writer = progressWriter{}

// progressIsTTY reports whether build progress goes to an interactive
// terminal. Piped output (pnpm on Windows, CI, a log file) is plain lines.
func progressIsTTY() bool {
	progressOutput.mu.Lock()
	w := progressOutput.w
	progressOutput.mu.Unlock()
	f, ok := w.(*os.File)
	if !ok || f != os.Stdout {
		return false
	}
	return colorEnabled()
}

// goProgress turns on progress reporting for the go commands of a native
// build and returns the function that turns it off again.
func (b *Builder) goProgress() func() {
	cfg := &gostep.Config{W: progressWriter{}, TTY: progressIsTTY(), Verbose: b.Verbose}
	if colorEnabled() {
		cfg.Green, cfg.Reset = cGreen, cReset
	}
	return gostep.Configure(cfg)
}

// nativeGoPreflight runs the first-run checks (missing Go, toolchain and
// module downloads) once per Builder, before the first go command that
// would otherwise run silently for minutes.
func (b *Builder) nativeGoPreflight() []diag.Diagnostic {
	if b.nativeGoPreDone {
		return nil
	}
	b.nativeGoPreDone = true
	f := gostep.Preflight(gostep.Options{Root: b.Root, Env: goenv.Env(b.Root), ModulePath: nativeGoModulePath})
	if f == nil {
		return nil
	}
	return []diag.Diagnostic{preflightDiag(f)}
}

func preflightDiag(f *gostep.Failure) diag.Diagnostic {
	switch f.Kind {
	case gostep.KindMissingGo:
		return needGoDiag("the app has Go host code, which is compiled with the Go toolchain")
	case gostep.KindToolchain:
		return diag.New("go.mod", 1, 1, "downloading the Go "+f.Version+" toolchain failed:\n"+failureDetail(f),
			"go.mod asks for Go "+f.Version+"; check the network and GOPROXY, or install Go "+f.Version+" or newer from "+goInstallURL, "").WithCode(diag.CodeNativeGoBuild)
	default:
		return diag.New("go.mod", 1, 1, "downloading the app's Go modules failed:\n"+failureDetail(f),
			"check the network and GOPROXY (or GOFLAGS=-mod=mod and GONOSUMDB for private modules), then run go mod download in the project", "").WithCode(diag.CodeNativeGoBuild)
	}
}

func failureDetail(f *gostep.Failure) string {
	msg := f.Output
	if msg == "" {
		msg = f.Msg
	}
	return indent("$ " + f.Command + "\n" + msg)
}

const goInstallURL = "https://go.dev/doc/install"
