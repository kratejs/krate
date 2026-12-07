package irtree

import (
	"sort"
	"strconv"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// Module chunks.
//
// A project module loaded with import() from page code is compiled to an ES
// module of its own. It is not a page: there is no component tree and no HTML,
// only its exports and what they reach, declared the way the page script
// declares module functions (hoistToPage). JSX in a function body is the
// reactive h() form of a runtime component, so `mount(() => <Scene />, el)`
// in the chunk builds the same DOM, and hands a renderer component the same
// children thunk, as the page script would.

// ModuleChunk is the compiled code of a module loaded with import().
type ModuleChunk struct {
	// Decls are the declarations of the exports and everything they reach,
	// followed by the module setup statements, in the order they run.
	Decls []string
	// Missing lists the roots that could not be declared: not a function or
	// a top-level binding the compiler can bring into the chunk.
	Missing  []string
	Warnings []diag.Diagnostic
	Errors   []error
}

// BuildModuleChunk compiles the bindings named by roots (functions and
// top-level bindings of the bundled program) with everything they reach.
// key names the chunk: module state created once (__krateModule) is keyed
// with it, apart from the state of the page that loads the chunk.
func BuildModuleChunk(prog *ast.Program, ann *Annotations, opts BuildOptions, roots []string, key string) *ModuleChunk {
	b := newBuilder(prog, ann, opts)
	b.moduleKeyPrefix = key + ":"
	b.hoistToPage(roots, true)
	out := &ModuleChunk{}
	for _, name := range roots {
		if !b.sharedSeen[name] && !b.sharedSeen["fn "+name] {
			out.Missing = append(out.Missing, name)
		}
	}
	sort.Strings(out.Missing)
	out.Decls = append(out.Decls, b.sharedModuleVars...)
	// The setup statements come with the declarations they read. One that is
	// also declared above is the same value: a `var` may be declared twice,
	// and a value that runs code is created once (__krateModule).
	out.Decls = append(out.Decls, b.moduleInitBlock()...)
	out.Warnings = b.warnings
	out.Errors = b.buildErrs
	return out
}

// moduleKey returns the quoted __krateModule key of a module value or
// statement. Page scripts use the bare key; a module chunk prefixes its own.
func (b *builder) moduleKey(key string) string {
	return strconv.Quote(b.moduleKeyPrefix + key)
}
