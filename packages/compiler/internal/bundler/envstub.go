package bundler

import (
	"reflect"
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
)

var memberExprType = reflect.TypeOf(&ast.MemberExpr{})

// stubUnexposedEnv makes the process.env reads left after Define (variables
// without a public prefix) read as undefined in client and statically
// rendered code, which is what KR8310 tells the author and what the browser
// bundles do (process.env is {} there). The build-time renderer then sees an
// empty object instead of an unresolved `process`, so a module value such as
// `${process.env.BASE_PATH || ""}/logo.png` still renders. Server and runtime
// modules keep the real environment.
func stubUnexposedEnv(src string, prog *ast.Program, class ComponentClass) {
	if prog == nil || (class != ComponentClassClient && class != ComponentClassStatic) {
		return
	}
	if !strings.Contains(src, "process.env") {
		return
	}
	if strings.Contains(src, "use server") || exportsAsyncFunction(prog) || bindsTopLevel(prog, "process") {
		return
	}
	seen := map[uintptr]bool{}
	var walk func(v reflect.Value)
	walk = func(v reflect.Value) {
		switch v.Kind() {
		case reflect.Pointer:
			if v.IsNil() || seen[v.Pointer()] {
				return
			}
			seen[v.Pointer()] = true
			if v.Type() == memberExprType {
				stubEnvRoot(v.Interface().(*ast.MemberExpr))
			}
			walk(v.Elem())
		case reflect.Interface:
			if !v.IsNil() {
				walk(v.Elem())
			}
		case reflect.Struct:
			for i := 0; i < v.NumField(); i++ {
				if v.Type().Field(i).IsExported() {
					walk(v.Field(i))
				}
			}
		case reflect.Slice, reflect.Array:
			for i := 0; i < v.Len(); i++ {
				walk(v.Index(i))
			}
		case reflect.Map:
			it := v.MapRange()
			for it.Next() {
				walk(it.Value())
			}
		}
	}
	walk(reflect.ValueOf(prog))
}

// stubEnvRoot turns `process.env` into `{ env: {} }.env`: every read of a
// variable is undefined, and an assignment still has an object to write to.
func stubEnvRoot(m *ast.MemberExpr) {
	if m.Computed {
		return
	}
	prop, ok := m.Property.(*ast.Identifier)
	if !ok || prop.Name != "env" {
		return
	}
	id, ok := m.Object.(*ast.Identifier)
	if !ok || id.Name != "process" {
		return
	}
	m.Object = &ast.ObjectExpr{Position: id.Position, Properties: []*ast.ObjectProp{
		{Key: "env", Value: &ast.ObjectExpr{Position: id.Position}},
	}}
}

// bindsTopLevel reports whether the module imports or declares name.
func bindsTopLevel(prog *ast.Program, name string) bool {
	for _, stmt := range prog.Body {
		switch s := stmt.(type) {
		case *ast.ImportStmt:
			if s.Default == name || s.Namespace == name {
				return true
			}
			for _, n := range s.Named {
				if n.Local == name || (n.Local == "" && n.Remote == name) {
					return true
				}
			}
		case *ast.VarStmt:
			for _, d := range s.Decls {
				if d.Name == name {
					return true
				}
			}
		case *ast.FnDecl:
			if s.Name == name {
				return true
			}
		}
	}
	return false
}
