package build

import (
	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// pagesDataExports maps the Next.js Pages Router data functions Krate never
// calls to what replaces each of them.
var pagesDataExports = map[string]string{
	"getStaticProps":     "make the default export `async` and read the data there (`export const revalidate = 60` makes it ISR), or import the data at module level",
	"getStaticPaths":     "export `generateStaticParams()` returning the params objects instead",
	"getServerSideProps": "make the default export `async`, read the data there and add `export const dynamic = \"force-dynamic\"` to render per request",
	"getInitialProps":    "make the default export `async`, read the data there and add `export const dynamic = \"force-dynamic\"` to render per request",
}

// pagesDataExportWarnings reports each Pages Router data export of a page:
// the build never calls it, so the page would render without its props.
func pagesDataExportWarnings(page, source string, prog *ast.Program) []diag.Diagnostic {
	var out []diag.Diagnostic
	report := func(name string, pos ast.Pos) {
		hint, ok := pagesDataExports[name]
		if !ok {
			return
		}
		out = append(out, warnAt(page, source, pos, diag.CodePagesDataExport,
			"`"+name+"` is never called: Krate does not run Next.js Pages Router data functions, so the page renders without its props", hint))
	}
	for _, stmt := range prog.Body {
		exp, ok := stmt.(*ast.ExportStmt)
		if !ok {
			continue
		}
		switch d := exp.Declaration.(type) {
		case *ast.FnDecl:
			report(d.Name, exp.Position)
		case *ast.VarStmt:
			for _, decl := range d.Decls {
				report(decl.Name, exp.Position)
			}
		}
		for _, n := range exp.Named {
			report(n.Remote, exp.Position)
		}
		for _, n := range exp.ReexportNamed {
			report(n.Remote, exp.Position)
		}
	}
	return out
}
