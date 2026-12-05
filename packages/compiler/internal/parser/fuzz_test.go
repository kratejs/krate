package parser_test

import (
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

// FuzzParse checks that the parser never panics or hangs, and that for any
// input that parses cleanly, printing the AST yields source that re-parses
// without errors and prints identically (printing is idempotent).
func FuzzParse(f *testing.F) {
	f.Add("import x from \"m\";")
	f.Add("export default function Page() { return <p>hi</p>; }")
	f.Add("<div><Head>Title</Head><main>{items.map(i => <li key={i}>{i}</li>)}</main></div>")
	f.Add("const t = `hello ${name}!`;")
	f.Add("function outer(a) { return function inner(b) { return a + b; }; }")
	f.Add(`const re = /(foo|bar)+/gi;`)
	f.Add("function f(x: number): string { return x.toString(); }")
	f.Add("const s = \"unterminated")
	f.Add("const r = /unterminated")
	f.Add(string([]byte{0xff, 0xfe, 0x00, 0x41}))
	f.Add("\x00\xff\x80\x00")
	for _, tc := range shapeCases {
		f.Add(tc.src)
	}

	f.Fuzz(func(t *testing.T, src string) {
		// Keep generated inputs bounded so one pathological case cannot stall
		// the fuzz worker past its deadline.
		if len(src) > 16*1024 {
			t.Skip()
		}
		p := parser.New(lexer.New(src).Tokenize())
		p.SetSource(src)
		prog := p.ParseProgram()
		if len(p.Errors()) > 0 {
			return
		}
		out := astprint.Print(prog)
		p2 := parser.New(lexer.New(out).Tokenize())
		prog2 := p2.ParseProgram()
		if errs := p2.Errors(); len(errs) > 0 {
			t.Fatalf("printed output does not re-parse:\nsource: %q\nprinted: %q\nerror: %v", src, out, errs[0])
		}
		if again := astprint.Print(prog2); again != out {
			t.Fatalf("printing is not idempotent:\nsource: %q\nfirst:  %q\nsecond: %q", src, out, again)
		}
	})
}

// FuzzParseTypeScript checks that TypeScript mode, with its type grammar and
// lowering, never panics or hangs.
func FuzzParseTypeScript(f *testing.F) {
	for _, src := range []string{
		"enum E { A, B = A << 1, C = 'c' } export const x = E.B",
		"namespace A.B { export const x = 1; export function f() { return x } }",
		"class P extends Q { constructor(private a: number) { super() } }",
		"import x = require('y'); export = x",
		"const f = <T,>(x: T): x is T => true; let m: Map<string, Set<number>>= new Map()",
		"type A<T> = T extends infer U extends string ? { [K in keyof U]?: U[K] } : `a${T}`",
		"x = a ? (b) : c => d; y = f<T>(x)! as unknown satisfies Z",
		"declare global { interface W { x: number } } export type { A } from 'b'",
		"let a: infer A extends infer B extends infer C extends infer D extends infer E",
		"x = <const>['a']; abstract class C<in out T> { abstract m(): void; [k: string]: any }",
	} {
		f.Add(src, false)
		f.Add(src, true)
	}
	f.Fuzz(func(t *testing.T, src string, jsx bool) {
		if len(src) > 16*1024 {
			t.Skip()
		}
		path := "fuzz.ts"
		if jsx {
			path = "fuzz.tsx"
		}
		p := parser.New(lexer.ForFile(path, src).Tokenize())
		p.EnableTypeScript(path)
		p.SetSource(src)
		prog := p.ParseProgram()
		if len(p.Errors()) == 0 {
			p.ValueReferences()
			astprint.Print(prog)
		}
	})
}
