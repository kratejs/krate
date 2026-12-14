package plugin

import (
	"encoding/json"
	"fmt"
	"strings"
	"sync"

	"github.com/kratejs/krate/packages/compiler/internal/pluginapi"
	"github.com/kratejs/krate/packages/compiler/internal/version"
)

// krateCapabilities backs the richer `krate` object handed to JS plugin hooks.
// It carries build-wide metadata plus the side-effects produced by the
// capability host functions (emitFile/injectHead/injectCSS), which are merged
// into the hook's returned output after it runs. A fresh value is created per
// hook invocation, so one hook cannot observe another's emissions.
type krateCapabilities struct {
	Root     string
	OutDir   string
	PagesDir string
	DevMode  bool
	Pages    []string
	Version  string
	Config   interface{}

	// hookName and hookCtx are serialized on demand by _krate_hookInput, so a
	// plugin that does not implement the hook never pays for the encoding.
	hookName string
	hookCtx  interface{}

	mu       sync.Mutex
	files    []fileEntry
	headHTML []string
	rawCSS   []string
}

// newKrateCapabilities assembles the metadata for a hook invocation.
func newKrateCapabilities(root, outDir string, env CommunityEnv, hookName string, hookCtx interface{}) *krateCapabilities {
	pages := pagesFromCtx(hookCtx)
	if pages == nil {
		pages = []string{}
	}
	return &krateCapabilities{
		Root:     root,
		OutDir:   outDir,
		PagesDir: env.PagesDir,
		DevMode:  env.DevMode,
		Pages:    pages,
		Version:  version.Value, Config: env.Config,
		hookName: hookName,
		hookCtx:  hookCtx,
	}
}

// metadata returns the serializable fields of the krate object. Functions are
// attached in the invocation script (JSON cannot carry them).
func (c *krateCapabilities) metadata() map[string]interface{} {
	return map[string]interface{}{
		"root":        c.Root,
		"projectRoot": c.Root,
		"outDir":      c.OutDir,
		"pagesDir":    c.PagesDir,
		"devMode":     c.DevMode,
		"dev":         c.DevMode,
		"pages":       c.Pages,
		"version":     c.Version,
		"config":      c.Config,
	}
}

// applyTo merges capability side-effects into the hook's output envelope before
// it is applied to the build.
func (c *krateCapabilities) applyTo(output *communityOutput) {
	c.mu.Lock()
	defer c.mu.Unlock()

	if len(c.files) > 0 {
		output.Files = append(output.Files, c.files...)
	}
	if len(c.headHTML) > 0 {
		joined := strings.Join(c.headHTML, "")
		if output.HeadHTML == nil {
			output.HeadHTML = new(string)
		}
		*output.HeadHTML += joined
	}
	if len(c.rawCSS) > 0 {
		joined := strings.Join(c.rawCSS, "\n")
		if output.RawCSS == nil {
			output.RawCSS = new(string)
		}
		if *output.RawCSS != "" {
			*output.RawCSS += "\n"
		}
		*output.RawCSS += joined
	}
}

// Passing an error through modernc QuickJS's host callback makes it format
// a Go string as a C vararg and abort under checkptr. Only failures take
// this path. Hook JSON and file contents cross the bridge as plain strings.
type pluginHostFailure struct {
	Message string `json:"__krateFailure"`
}

// registerKrateHostFuncs installs the Go-backed capability functions on the VM.
// The invocation script then exposes them as methods on `krate`. The functions
// read the current invocation's capabilities from vm.cap (set before each hook
// runs), so they are registered once per pooled VM rather than per invocation.
func registerKrateHostFuncs(vm *pluginVM) error {
	rt := vm.rt
	register := func(name string, call func([]any) (any, error)) error {
		return rt.RegisterFunc(name, func(args []any) (out any, err error) {
			// Preserve RegisterFunc's panic containment without returning
			// a Go error across the same boundary.
			defer func() {
				if rec := recover(); rec != nil {
					err = fmt.Errorf("host function %q panicked: %v", name, rec)
				}
				if err != nil {
					out, err = pluginHostFailure{Message: err.Error()}, nil
				}
			}()
			return call(args)
		})
	}
	currentCap := func() (*krateCapabilities, error) {
		c := vm.cap
		if c == nil {
			return nil, fmt.Errorf("krate capability used outside a hook invocation")
		}
		return c, nil
	}

	// _krate_hookInput returns the hook context and the krate metadata as one
	// JSON document. The invocation script calls it only once the plugin is
	// known to implement the hook, then parses it with JSON.parse: embedding
	// the (page-sized, for AfterParse an entire AST) context in the script
	// source made QuickJS lex and compile it as JavaScript on every call.
	if err := register("_krate_hookInput", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		ctxJSON, err := marshalHookContext(cap.hookName, cap.hookCtx)
		if err != nil {
			return nil, fmt.Errorf("serializing hook context: %w", err)
		}
		krateJSON, err := json.Marshal(cap.metadata())
		if err != nil {
			return nil, fmt.Errorf("serializing krate metadata: %w", err)
		}
		var sb strings.Builder
		sb.Grow(len(ctxJSON) + len(krateJSON) + 20)
		sb.WriteString(`{"ctx":`)
		sb.Write(ctxJSON)
		sb.WriteString(`,"krate":`)
		sb.Write(krateJSON)
		sb.WriteString(`}`)
		return sb.String(), nil
	}); err != nil {
		return err
	}

	if err := register("_krate_resolveFile", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		spec, err := stringArg(args, 0, "resolveFile")
		if err != nil {
			return nil, err
		}
		return pluginapi.Resolve(cap.Root, spec)
	}); err != nil {
		return err
	}

	if err := register("_krate_readFile", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		spec, err := stringArg(args, 0, "readFile")
		if err != nil {
			return nil, err
		}
		return pluginapi.ReadFile(cap.Root, spec)
	}); err != nil {
		return err
	}

	if err := register("_krate_emitFile", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		path, err := stringArg(args, 0, "emitFile")
		if err != nil {
			return nil, err
		}
		content, err := stringArg(args, 1, "emitFile")
		if err != nil {
			return nil, err
		}
		cap.mu.Lock()
		cap.files = append(cap.files, fileEntry{Path: path, Content: content})
		cap.mu.Unlock()
		return nil, nil
	}); err != nil {
		return err
	}

	if err := register("_krate_writeFileToRoot", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		rel, err := stringArg(args, 0, "writeFileToRoot")
		if err != nil {
			return nil, err
		}
		content, err := stringArg(args, 1, "writeFileToRoot")
		if err != nil {
			return nil, err
		}
		if err := pluginapi.WriteFileToRoot(cap.Root, rel, []byte(content)); err != nil {
			return nil, err
		}
		return nil, nil
	}); err != nil {
		return err
	}

	if err := register("_krate_injectHead", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		html, err := stringArg(args, 0, "injectHead")
		if err != nil {
			return nil, err
		}
		cap.mu.Lock()
		cap.headHTML = append(cap.headHTML, html)
		head, css := strings.Join(cap.headHTML, ""), strings.Join(cap.rawCSS, "\n")
		cap.mu.Unlock()
		return injectResult{HeadHTML: head, RawCSS: css}, nil
	}); err != nil {
		return err
	}

	if err := register("_krate_injectCSS", func(args []any) (any, error) {
		cap, err := currentCap()
		if err != nil {
			return nil, err
		}
		css, err := stringArg(args, 0, "injectCSS")
		if err != nil {
			return nil, err
		}
		cap.mu.Lock()
		cap.rawCSS = append(cap.rawCSS, css)
		head, cssOut := strings.Join(cap.headHTML, ""), strings.Join(cap.rawCSS, "\n")
		cap.mu.Unlock()
		return injectResult{HeadHTML: head, RawCSS: cssOut}, nil
	}); err != nil {
		return err
	}

	// krate.log is diagnostic output (verbose-only); krate.warn is always shown.
	// Both go through the runtime's console so they carry the [plugin:<name>]
	// prefix and are indistinguishable from console.* in destination.
	if err := register("_krate_log", func(args []any) (any, error) {
		if verbose.Load() {
			rt.Log(args)
		}
		return nil, nil
	}); err != nil {
		return err
	}

	if err := register("_krate_warn", func(args []any) (any, error) {
		rt.Warn(args)
		return nil, nil
	}); err != nil {
		return err
	}

	return nil
}

// injectResult is the value krate.injectHead/injectCSS return. It is a struct
// (not a map) because the QuickJS host-function bridge JSON-encodes structs but
// cannot marshal a bare map.
type injectResult struct {
	HeadHTML string `json:"headHTML"`
	RawCSS   string `json:"rawCSS"`
}

// stringArg extracts a required string argument for a host function.
func stringArg(args []any, i int, fn string) (string, error) {
	if len(args) <= i {
		return "", fmt.Errorf("krate.%s requires %d argument(s)", fn, i+1)
	}
	s, ok := args[i].(string)
	if !ok {
		return "", fmt.Errorf("krate.%s argument %d must be a string", fn, i+1)
	}
	return s, nil
}

// pagesFromCtx derives the current page list from a hook context.
func pagesFromCtx(hookCtx interface{}) []string {
	switch c := hookCtx.(type) {
	case *BuildHookCtx:
		return c.Pages
	case *BuildResultHookCtx:
		pages := make([]string, 0, len(c.Pages))
		for _, p := range c.Pages {
			pages = append(pages, p.Page)
		}
		return pages
	case *ParseHookCtx:
		return []string{c.Page}
	case *MarkdownHookCtx:
		return []string{c.Page}
	case *RenderHookCtx:
		return []string{c.Page}
	case *PageHookCtx:
		return []string{c.Page}
	}
	return nil
}
