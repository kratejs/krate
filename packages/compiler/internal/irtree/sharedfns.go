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

// hoistStateFn declares the module helper name, and everything it reaches, at
// the top of the page script. It reports false when the helper stays in the
// component scope.
func (b *builder) hoistStateFn(name string) bool {
	if !b.readsModuleState(name) {
		return false
	}
	b.hoistToPage([]string{name}, true)
	return b.sharedSeen["fn "+name]
}

// pageFn returns the module function a page-level declaration can bring with
// it: a helper or a component of the project, or nil.
func (b *builder) pageFn(name string) *ast.FnDecl {
	fn := b.functions[name]
	if fn == nil || isCompiledSource(b, name) {
		return nil
	}
	return fn
}

// hoistToPage declares roots (module bindings and functions) at the top of the
// page script together with everything they reach: the bindings and functions
// a function body reads, those an initializer reads, and so on. Code declared
// in the page script cannot see a component scope, so a reader hoisted
// without one of its bindings throws on the first call.
//
// With replay, the module statements that assign the hoisted bindings
// (`_x = new WeakMap()` after a bare `var _x;`) run once after the
// declarations, with what they read.
func (b *builder) hoistToPage(roots []string, replay bool) {
	if b.sharedSeen == nil {
		b.sharedSeen = map[string]bool{}
	}
	binds := map[string]bool{}     // bindings this pass declares
	fnJS := map[string]string{}    // functions this pass declares
	reads := map[string][]string{} // per binding or "fn "+name: the names it reads
	var visit func(name string)
	follow := func(key string, refs map[string]bool, self string) {
		names := make([]string, 0, len(refs))
		for ref := range refs {
			if ref != self {
				names = append(names, ref)
			}
		}
		sort.Strings(names)
		reads[key] = names
		for _, ref := range names {
			visit(ref)
		}
	}
	visit = func(name string) {
		if b.isModuleBinding(name) {
			if binds[name] || b.sharedSeen[name] {
				return
			}
			binds[name] = true
			follow(name, b.moduleInitRefs(name, b.moduleInitJS(name)), name)
			return
		}
		if _, ok := fnJS[name]; ok || b.sharedSeen["fn "+name] {
			return
		}
		fn := b.pageFn(name)
		if fn == nil {
			return
		}
		js := b.fnJS(name, fn)
		if js == "" {
			return
		}
		fnJS[name] = js
		follow("fn "+name, jsIdentRefs(js), name)
	}
	sorted := append([]string(nil), roots...)
	sort.Strings(sorted)
	for _, name := range sorted {
		visit(name)
	}
	var stmts []int
	if replay {
		picked := map[int]bool{}
		for grew := true; grew; {
			grew = false
			for i, js := range b.moduleStmtJS() {
				if js == "" || picked[i] || b.sharedSeen[stmtKey(i)] {
					continue
				}
				if _, setup := b.clientStmtKeys[b.moduleStmts[i]]; setup {
					continue
				}
				refs := jsIdentRefs(js)
				hit := false
				for ref := range refs {
					if binds[ref] {
						hit = true
						break
					}
				}
				if !hit {
					continue
				}
				picked[i], grew = true, true
				stmts = append(stmts, i)
				follow(stmtKey(i), refs, "")
			}
		}
		sort.Ints(stmts)
	}

	// Function declarations hoist within the page script, so they go first in
	// any order; the bindings follow in the order their initializers need.
	names := make([]string, 0, len(fnJS))
	for name := range fnJS {
		names = append(names, name)
	}
	sort.Strings(names)
	for _, name := range names {
		b.sharedSeen["fn "+name] = true
		b.sharedModuleVars = append(b.sharedModuleVars, fnJS[name])
	}
	for _, name := range hoistOrder(binds, reads) {
		b.sharedSeen[name] = true
		if decl := b.moduleVarDecl(name); decl != "" {
			b.sharedModuleVars = append(b.sharedModuleVars, decl)
		}
	}
	for _, i := range stmts {
		key := stmtKey(i)
		b.sharedSeen[key] = true
		b.sharedModuleVars = append(b.sharedModuleVars, "__krateModule("+strconv.Quote(key)+",function(){"+b.moduleStmtJS()[i]+"})")
	}
}

func stmtKey(i int) string { return "#stmt" + strconv.Itoa(i) }

// hoistOrder sorts binds so each binding follows the bindings its initializer
// reads, directly or through the functions it names: `const p = make()` runs
// make at its declaration, so what make reads is declared first. A direct
// read is certain and a read through a function is not (the scan of a
// function's text also sees object keys and local names), so a through edge
// that contradicts a direct read is dropped: with `const {a} = make()`
// (a reads the module record make's result is stored in) and make returning
// `{a: ...}`, the record still goes before a.
func hoistOrder(binds map[string]bool, reads map[string][]string) []string {
	// through returns the bindings reached from name's reads through functions.
	through := func(name string) []string {
		var out []string
		seen := map[string]bool{}
		var walk func(key string)
		walk = func(key string) {
			for _, ref := range reads[key] {
				if binds[ref] {
					if !seen[ref] {
						seen[ref] = true
						out = append(out, ref)
					}
					continue
				}
				if fk := "fn " + ref; !seen[fk] {
					seen[fk] = true
					walk(fk)
				}
			}
		}
		for _, ref := range reads[name] {
			if !binds[ref] {
				if fk := "fn " + ref; !seen[fk] {
					seen[fk] = true
					walk(fk)
				}
			}
		}
		sort.Strings(out)
		return out
	}
	names := make([]string, 0, len(binds))
	for name := range binds {
		names = append(names, name)
	}
	sort.Strings(names)
	// direct reports whether from reads to, directly or through other
	// bindings' direct reads.
	direct := func(from, to string) bool {
		seen := map[string]bool{from: true}
		stack := []string{from}
		for len(stack) > 0 {
			cur := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			for _, ref := range reads[cur] {
				if ref == to {
					return true
				}
				if binds[ref] && !seen[ref] {
					seen[ref] = true
					stack = append(stack, ref)
				}
			}
		}
		return false
	}
	var out []string
	state := map[string]int{} // 1 visiting, 2 done
	var visit func(string)
	visit = func(name string) {
		if state[name] != 0 {
			return
		}
		state[name] = 1
		for _, ref := range reads[name] {
			if binds[ref] {
				visit(ref)
			}
		}
		for _, ref := range through(name) {
			if direct(ref, name) {
				continue
			}
			visit(ref)
		}
		state[name] = 2
		out = append(out, name)
	}
	for _, name := range names {
		visit(name)
	}
	return out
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
