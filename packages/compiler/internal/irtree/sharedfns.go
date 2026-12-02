package irtree

import (
	"sort"
	"strconv"

	"github.com/kratejs/krate/packages/compiler/ast"
)

// Module functions with module state.
//
// A module function that reads module state (a top-level let/var, see
// hoistSharedModuleVars) is declared once at the top of the page script, with
// the module bindings and functions it reads, instead of once per component
// that calls it: every component calls the same function on the same state,
// as one module instance would, and the page ships its code once.

// helperFn returns the module helper function called name, or nil.
func (b *builder) helperFn(name string) *ast.FnDecl {
	fn := b.functions[name]
	if fn == nil || b.ann.UsedComponents[name] || isCompiledSource(b, name) {
		return nil
	}
	return fn
}

// fnJS renders a module helper under name, outside any component.
func (b *builder) fnJS(name string, fn *ast.FnDecl) string {
	if fn.Name != name {
		renamed := *fn
		renamed.Name = name
		fn = &renamed
	}
	return b.reactifier().renderFnDeclJS(fn, nil)
}

// readsModuleState reports whether the module helper name reads a shared
// module let/var, itself or through the helpers it calls.
func (b *builder) readsModuleState(name string) bool {
	if v, ok := b.stateReaders[name]; ok {
		return v
	}
	if b.stateReaders == nil {
		b.stateReaders = map[string]bool{}
	}
	b.stateReaders[name] = false // a cycle adds nothing
	fn := b.helperFn(name)
	if fn == nil || b.stateFns[fn] {
		return false
	}
	found := false
	for ref := range jsIdentRefs(b.fnJS(name, fn)) {
		if ref == name {
			continue
		}
		if (b.moduleLets[ref] && b.isModuleBinding(ref)) || b.readsModuleState(ref) {
			found = true
			break
		}
	}
	b.stateReaders[name] = found
	return found
}

// hoistStateFn declares the module helper name, and the module bindings and
// helpers it reads, at the top of the page script. It reports false when the
// helper stays in the component scope.
func (b *builder) hoistStateFn(name string) bool {
	if !b.readsModuleState(name) {
		return false
	}
	b.hoistHelper(name)
	return true
}

func (b *builder) hoistHelper(name string) {
	key := "fn " + name
	if b.sharedSeen[key] {
		return
	}
	fn := b.helperFn(name)
	if fn == nil {
		return
	}
	js := b.fnJS(name, fn)
	if js == "" {
		return
	}
	if b.sharedSeen == nil {
		b.sharedSeen = map[string]bool{}
	}
	b.sharedSeen[key] = true
	b.sharedModuleVars = append(b.sharedModuleVars, js)
	b.hoistReads(js, name)
}

// hoistReads hoists the module bindings and helpers that js reads.
func (b *builder) hoistReads(js, self string) {
	refs := jsIdentRefs(js)
	names := make([]string, 0, len(refs))
	for ref := range refs {
		if ref != self {
			names = append(names, ref)
		}
	}
	sort.Strings(names)
	closure := map[string]bool{}
	var add func(string)
	add = func(n string) {
		if closure[n] || !b.isModuleBinding(n) {
			return
		}
		closure[n] = true
		for ref := range b.moduleInitRefs(n, b.moduleInitJS(n)) {
			add(ref)
		}
	}
	var helpers []string
	for _, n := range names {
		if b.isModuleBinding(n) {
			add(n)
		} else if b.helperFn(n) != nil {
			helpers = append(helpers, n)
		}
	}
	// The module statements that assign those bindings (`_x = new WeakMap()`
	// after a bare `var _x;`) run once after their declarations, with what
	// they read.
	var replay []int
	picked := map[int]bool{}
	for grew := true; grew; {
		grew = false
		for i, js := range b.moduleStmtJS() {
			key := "#stmt" + strconv.Itoa(i)
			if js == "" || picked[i] || b.sharedSeen[key] {
				continue
			}
			if _, setup := b.clientStmtKeys[b.moduleStmts[i]]; setup {
				continue
			}
			stmtRefs := jsIdentRefs(js)
			hit := false
			for ref := range stmtRefs {
				if closure[ref] {
					hit = true
					break
				}
			}
			if !hit {
				continue
			}
			picked[i], grew = true, true
			replay = append(replay, i)
			for ref := range stmtRefs {
				if b.isModuleBinding(ref) {
					add(ref)
				} else if b.helperFn(ref) != nil {
					helpers = append(helpers, ref)
				}
			}
		}
	}
	sort.Ints(replay)
	for _, n := range b.moduleConstOrder(closure) {
		if b.sharedSeen[n] {
			continue
		}
		if decl := b.moduleVarDecl(n); decl != "" {
			b.sharedSeen[n] = true
			b.sharedModuleVars = append(b.sharedModuleVars, decl)
			// An initializer may call a helper.
			for ref := range jsIdentRefs(decl) {
				if !b.isModuleBinding(ref) && b.helperFn(ref) != nil {
					helpers = append(helpers, ref)
				}
			}
		}
	}
	for _, i := range replay {
		key := "#stmt" + strconv.Itoa(i)
		b.sharedSeen[key] = true
		b.sharedModuleVars = append(b.sharedModuleVars, "__krateModule("+strconv.Quote(key)+",function(){"+b.moduleStmtJS()[i]+"})")
	}
	for _, h := range helpers {
		b.hoistHelper(h)
	}
}

// moduleStmtJS renders the module statements once per builder.
func (b *builder) moduleStmtJS() []string {
	if b.moduleStmtsJS == nil {
		b.moduleStmtsJS = make([]string, len(b.moduleStmts))
		for i, st := range b.moduleStmts {
			b.moduleStmtsJS[i] = renderStmtJS(st, nil)
		}
	}
	return b.moduleStmtsJS
}
