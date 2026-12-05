package tsstrip

import "testing"

// directFixtures are sources the direct parse must handle itself, each giving
// the same tree as the esbuild path. They cover what the repository corpus
// does not: TypeScript ambiguities, the lowered constructs and renaming.
var directFixtures = []struct{ name, path, src string }{
	{"generic call or comparison", "a.ts", "const a = f<T>(x); const b = a < b > c; const c = f<T>\nconst d = 1"},
	{"instantiation expressions", "a.ts", "x = f<T>, y = g<U>.h; z = h<T>\n(1)"},
	{"line break before type arguments", "a.ts", "x = a\n<b>(c); y = new Foo\n<string>(1)"},
	{"nested generics", "a.ts", "new Map<string, Set<Array<number>>>(); let x: Foo<Bar<Baz>>= y"},
	{"generic arrows in tsx", "a.tsx", "const g = <T,>(x: T): x is T => true; const h = async <T extends object = {}>(x?: T) => <div>{x}</div>"},
	{"arrow return type in a call inside a conditional", "a.ts", "v = c ? x.map((m): m is string => !!m) : []; w = c ? [(a): number => a] : { f: (b): void => {} }"},
	{"parenthesized branches", "a.ts", "v = c ? d : e => f; w = c ? (x as any) : y; z = c ? (a) : (b) => 1"},
	{"function return types", "a.ts", "export const p = (...f: Array<(v: any) => any>): ((v: any) => any) => f[0]; const s = (): (() => void) => () => {}"},
	{"non-null then divide", "a.ts", "const n = x! / 2 / y!; const m = (a)! / 3; c.l = size.w! / -2; if (a! < b) {} q = a! > b; r = a!![0]!"},
	{"keyword property then divide", "a.ts", "x = a.return / 2 / a.in; y = a?.delete / 1"},
	{"type syntax", "a.ts", `let f: (a: number, ...b: string[]) => void
let g: new () => Foo; let h: abstract new (x: any) => Foo
type A = B extends C ? D : E
type F<T> = { [K in keyof T as ` + "`x${K & string}`" + `]?: T[K] }
type G = [a: string, b?: number, ...c: boolean[]]
type H = typeof import("x").Y<Z>
type J = unique symbol | readonly string[] | A[B][] | -1 | ` + "`a${string}b`" + `
type K<T> = T extends [infer U extends string, ...infer R] ? U : never
interface I<in out T> extends A<T>, B { (x: T): T; new (): I<T>; readonly [k: string]: any; get v(): T; set v(x: T); m?<U>(u: U): void }
export const used = 1`},
	{"casts", "a.ts", "x = y as unknown as Foo<Bar>[]; z = w satisfies Record<string, number>; let a = <any>y; let b = <const>['a']; (c as any) = 1; (<any>d).e = 2"},
	{"classes", "a.ts", `class A<T> extends B<T> implements C<T>, D { private x?: number; readonly y!: string; static z: T[] = []; declare w: any;
  abstract m(): void; public async n<U>(this: A<T>, u?: U): Promise<U> { return u! }; [key: string]: any
  public
  q = 1; over(a: string): void; over(a: any) {} }
export abstract class E { abstract x: number; protected abstract y(): void }`},
	{"assertion signatures", "a.ts", "function f(this: Window, a?: number): asserts a is number {} function g(x: any): asserts x {}"},
	{"ambient declarations", "a.ts", `declare global { interface Window { x: number } }
declare module "*.css" { const x: string; export default x }
declare namespace N { function f(): void; class C { m(): void } const y: number }
declare function f<T>(x: T): T
declare const v: number, w: string
declare enum Q { A }
declare class K<T> extends L<T> { constructor(x: number) }
export const z = 1`},
	{"type-only exports and imports", "a.ts", `import { T, v } from "./x"
import type D from "./y"
import { type F, G as H } from "./z"
import { U } from "./u"
import * as ns from "./n"
interface I {}
type Y = U | ns.Z
export { T, I, Y, v, D, Missing }
export type { Y as W }
export default I
let q: T; let h: H`},
	{"string import names", "a.ts", "import { 'a-b' as ab, c } from './x'\nexport const v = ab"},
	{"types inside patterns", "a.tsx", `export function P({ a = 1 as number, b = (x: string): number => x!.length, c = new Set<string>(), d = <T,>(t: T) => t }: Props) { return <i>{a}</i> }
const { e = f! } = g as any
const h = ({ onDone = () => {
  one()
  two()
} }: { onDone?: () => void }) => onDone`},
	{"shadowed names", "a.tsx", `import { signal } from "x"
const c = 1, n = 2
export const f = () => set((c) => c + 1)
function g(signal: any) { return signal }
function h() { const c = 2; { let c = 3; use(c) } return c }
export default function P({ n }: any) { const { c: c3, ...rest } = n; const o = { c3, n, rest }; return <p onClick={(n) => n}>{o.n}{c}</p> }
const window_ = 1; function i(document: any) { return globalThis.x + document }
function j() { return document }
const k = function k(q: number) { return k(q) }
class L { m(c: number) { return c } static { const n = 4 } }
for (let c = 0; c < 1; c++) { const n = c }
try {} catch (c) { c }
export { render as r } from "./h"
function m(render: any) { return render }`},
	{"shadowed import names", "a.ts", `import { signal, other, key, third } from "x"
function g(signal: any) { return signal }
function h(other: any) { return other.other }
const k = (key: any) => ({ key })
function m(third: any) { return third }
export const v = 1`},
	{"dynamic import specifiers", "a.ts", "export const a = () => import(`./x`)\nconst b = () => import('./' + 'y'); const c = (q: boolean, r: any) => import(q ? './x' : r ? `./y` : './' + `z`).then((m) => m)\nconst d = (q: boolean) => import(q ? './a.json' : './b.json', { with: { type: 'json' } })\nconst e = (q: boolean, o: any) => import(q ? './x' : './y', o); const f = (n: string) => import(`./${n}`); const g = (q: boolean) => import((q ? './x' : './y') as string)?.then(f)"},
	{"strings joined", "a.ts", "export const a = 'a' + 'b'; const b = a + 'c' + 'd' + a + `e`; const c = ('f' + 'g') + ('h' + 'i'); const d = 'j' + ('k' + a); const e = require('l' + 'm'); const f = `n`; const g = `o` + 'p'"},
	{"imports declared again", "a.ts", "import { Code } from 'a'\nimport { Code } from 'b'\nimport { a } from './a'\nconst a = Code"},
	{"shadowed component", "a.tsx", "const Item = () => <li />\nexport function L({ Item }: any) { return <ul><Item></Item><Item.Sub /><item /></ul> }"},
	{"shadowed in patterns", "a.ts", "const a = 1, b = 2\nfunction f({ a, x: b = a }: any, [c, ...d]: any) { return a + b + c + d }\nconst { z: q } = o; function g({ q, ...a }: any) { return q }"},
	{"shadowed enum and namespace parameter", "a.ts", "enum E { A }\nexport const v = E.A\nnamespace N { export const x = 1 }\nlog(N.x)"},
	{"parameter properties", "a.ts", "class P extends Q { x = 1; constructor(private a: number, readonly b = a) { super(); this.x = b } m(a: number) { return a } }"},
	{"enums", "a.ts", "export enum Color { Red, Green = 'g' }\nconst enum K { X = 1 << 2 }\nlog(Color.Red, K.X, Color)"},
	{"import equals and export assignment", "a.ts", "import fs = require('fs')\nimport A = fs.promises\nlog(A)\nexport = fs"},
	{"jsx type arguments", "a.tsx", "const el = <Select<string> a=\"1\" b={[] as number[]}>x</Select>; const s = <List<{ a: number }> />"},
	{"numbers and keys", "a.ts", "const n = [0xff, 1_000, 0b11, 0o7, 1e3, .5]; const o = { 0x10: 1, 1.50: 2 }"},
}

func TestDirectParseMatchesEsbuildOnFixtures(t *testing.T) {
	for _, f := range directFixtures {
		t.Run(f.name, func(t *testing.T) {
			if reason := compareParses(t, f.path, f.src); reason != "" {
				t.Errorf("not parsed directly: %s", reason)
			}
		})
	}
}

// Sources esbuild rejects must still be rejected: the direct parse may not
// accept them, and Parse reports esbuild's error.
func TestDirectParseRejectsWhatEsbuildRejects(t *testing.T) {
	for name, src := range map[string]string{
		"missing type":                 "let a: = 1",
		"broken object type":           "let a: { b: } = c",
		"broken type alias":            "type A = | ",
		"trailing type arguments":      "let a: Array<string,>",
		"bad type parameter modifier":  "function f<in T>() {}",
		"unnamed function":             "export function () {}",
		"greater than in jsx text":     "const a = <p>1 > 2</p>",
		"top level await then member":  "await .x",
		"await in a sync arrow":        "const f = () => await g()",
		"new.target in an arrow":       "const f = () => new.target",
		"duplicate export":             "export { a, a } from './x'",
		"this arrow parameter":         "const f = (this) => 1",
		"cast in tsx":                  "const a = <any>b",
		"ambiguous generic in tsx":     "const f = <T>(x: T) => x",
		"import type default and list": "import type A, { B } from './x'",
		"keyword import specifier":     "import { type default } from './x'",
		"declare followed by junk":     "function f() { return 1\n declare }",
		"duplicate enum member":        "enum E { A, A }",
		"assignment after as":          "x as any = 1",
		"declare method":               "class A { declare m() {} }",
		"method without body":          "const o = { m() }",
		"namespace return":             "namespace N { return 1 }",
		"unopened regexp group":        "const r = /a)b/",
		"optional with a default":      "const f = (x?= 1) => x",
		"private name in a type":       "let a: typeof #x",
	} {
		path := "case.ts"
		if name == "greater than in jsx text" || name == "cast in tsx" || name == "ambiguous generic in tsx" {
			path = "case.tsx"
		}
		_, esbuildErr := Strip(path, src, Options{})
		if esbuildErr == nil {
			t.Errorf("%s: esbuild accepts %q", name, src)
			continue
		}
		prog, errs := Parse(path, src, Options{})
		if prog != nil || len(errs) == 0 {
			t.Errorf("%s: %q was accepted", name, src)
		}
	}
}
