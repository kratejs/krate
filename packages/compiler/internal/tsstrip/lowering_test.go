package tsstrip

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
	"github.com/kratejs/krate/packages/native/jsruntime"
)

// The lowering tests run the same TypeScript twice, once lowered by the direct
// parse and once stripped by esbuild, and require the same observable results.

const harness = `
globalThis.__out = [];
globalThis.module = { exports: {} };
globalThis.require = (name) => ({ name, hello: () => "hi " + name });
function show(v, seen) {
  if (Object.is(v, -0)) return "-0";
  if (typeof v === "number" || v === undefined || v === null) return String(v);
  if (typeof v === "string") return JSON.stringify(v);
  if (typeof v === "boolean") return String(v);
  if (typeof v === "function") return "fn:" + v.name;
  seen = seen || [];
  if (seen.includes(v)) return "(cycle)";
  seen = seen.concat([v]);
  if (Array.isArray(v)) return "[" + v.map((x) => show(x, seen)).join(",") + "]";
  return "{" + Object.keys(v).map((k) => k + ":" + show(v[k], seen)).join(",") + "}";
}
globalThis.log = (...args) => { __out.push(args.map((a) => show(a)).join(" ")); };
globalThis.attempt = (f) => { try { log(f()); } catch (e) { log("throws " + e.constructor.name); } };
`

func execute(t *testing.T, code string) string {
	t.Helper()
	rt, err := jsruntime.New()
	if err != nil {
		t.Fatal(err)
	}
	defer rt.Close()
	if _, err := rt.Execute(harness); err != nil {
		t.Fatalf("harness: %v", err)
	}
	body := "try {\n" + code + "\n} catch (e) { __out.push('uncaught ' + e.constructor.name); }"
	if strings.Contains(code, "export ") {
		body = code
	}
	if _, err := rt.ExecuteModule(body); err != nil {
		t.Fatalf("executing:\n%s\n%v", code, err)
	}
	out, err := rt.Execute(`__out.concat(["module " + show(module.exports)]).join("\n")`)
	if err != nil {
		t.Fatal(err)
	}
	s, _ := out.(string)
	return s
}

var loweringCases = []struct{ name, src string }{
	{"numeric enum", `
enum Color { Red, Green = 5, Blue, "dark red" = 9, Last }
log(Color, Object.keys(Color), Color.Red, Color["dark red"], Color[Color.Blue], Color[10])
const key: string = "Green"; log(Color[key as keyof typeof Color])`},
	{"string and mixed enum", `
enum S { A = "a", B = "b", C = 1, D, E = ` + "`t`" + `, F = "x" + "y", G = F + "!" }
log(S, Object.keys(S), S.A, S.D, S.G)`},
	{"constant folding", `
enum N { A = 1.5, B, C = -2, D, G = 1e21, H, I = 100 / 3, J = -0, K, L = 1 << 31, M = ~~1.9, O = 7 % 3, P = 2 ** -1,
  Q = 5 & 3 | 8 ^ 1, R = -9 >> 1, T = -9 >>> 1, U = NaN, V = Infinity, W = -Infinity, X = 1 / 0, Y = (1 + 2) * 3, Z = 0x10, AA = 1_000, AB = 0b101 }
log(N, Object.keys(N))
log(N.A, N.B, N.C, N.D, N.H, N.I, N.J, N.K, N.L, N.M, N.O, N.P, N.Q, N.R, N.T, N.U, N.V, N.W, N.X, N.Y, N.Z, N.AA, N.AB)`},
	{"computed and forward members", `
let calls = 0
const next = () => ++calls * 10
enum E { A = next(), B = A + 1, C = B, D = "len".length, E_ = E.D * 2, F = G, G = 4, H = E.A + E.G, I = next() }
log(E, calls)
enum Auto { A = next(), B }
log(Auto, Auto.B)
enum Str { A = ` + "`${calls}`" + `, B = typeof calls, C = A + 1 }
log(Str)
enum Bools { T = !0, F = !1, N = null, U = undefined }
log(Bools)`},
	{"uses before the declaration", `
log(E.A, E["B"])
attempt(() => E[0])
enum E { A = 3, B = "b" }
log(E[3])`},
	{"writes and calls are not inlined", `
enum E { A = 1, B }
E.A = 20; E.A++; E.B += 5; log(E.A, E.B, E)
;({ x: E.A } = { x: 7 }); [E.B] = [8]
log(E)
delete (E as any).B; log(E, E?.A)
attempt(() => new (E as any).A())
attempt(() => (E as any).A())
log(E.A.toString(), typeof E.A, E.Missing)`},
	{"merged and const enums", `
enum M { A = 1 }
enum M { B = A + 1, C = M.B * 2 }
const enum K { X = 1 << 2, Y = X | 1 }
log(M, M.C, K.Y + K["X"], K)`},
	{"exported enums", `
export enum A { X }
export enum A { Y = 5 }
export const enum B { Z = A.Y }
log(A, B, B.Z)`},
	{"enums in scopes", `
enum Top { A = 1 }
function f() { enum L { B = Top.A + 1, C } return [L, L.C, Top.A] }
log(f(), f())
if (Top.A) { const enum M { N = 2 } log(M.N, M) }
const g = () => { enum Q { R = "r" } return Q }
log(g())
class K { m() { enum Z { W } return Z.W } static { enum Y { V = 3 } log(Y) } }
log(new K().m())`},
	{"enum referencing a later enum", `
enum Outer { A = Inner.B + 1 }
enum Inner { B = 1 }
log("unreached")`},
	{"enum with awkward names", `
enum E { constructor = 1, __proto__ = 2, "default" = 3, prototype, "a-b" = 8, NaN_ = 9 }
log(Object.keys(E), E.constructor, E.default, E.prototype, E["a-b"])`},
	{"namespace exports", `
namespace N {
  export const a = 1, b = a + 1
  export let c = b
  export var d = 4
  export let empty
  c = 50
  d++
  c += 1
  export function f() { return [a, c, d, hidden] }
  export class K { get v() { return a } }
  const hidden = "h"
  log(f(), new K().v, typeof empty)
  empty = 3
  ;({ v: c } = { v: 100 }); [d] = [200]
  for (c of [1, 2]) {}
  const o = { c, m: d, [a]: a }
  log(c, d, o, delete empty, typeof empty)
}
N.c = 900
log(N, N.f(), Object.keys(N))`},
	{"namespace calls keep no this", `
namespace N {
  export const who = function () { return this === undefined }
  export const tag = function (s) { return this === undefined }
  log(who(), tag` + "`x`" + `)
}`},
	{"dotted and nested namespaces", `
namespace A.B.C { export const x = 1 }
namespace A { export const y = B.C.x + 1; export namespace D { export const z = y + 1 } }
log(A, A.D.z, A.B.C.x)`},
	{"merged namespaces", `
namespace N { export const a = 1; export function f() { return a } export class K {} }
namespace N { export const b = a + f(); export const g = f; log(typeof K, a, f()) }
log(N, N.b)`},
	{"namespace merged with function, class and enum", `
function f() { return "f" }
namespace f { export const v = 1 }
class K { static s = 2 }
namespace K { export let v = K.s + 1; v++ }
enum E { A = 1, B }
namespace E { export function parse() { return E.B } }
log(f(), f.v, K.v, K.s, E, E.parse())`},
	{"exported and type-only namespaces", `
export namespace N { export const el = 1 }
export namespace N { export const el2 = el + 1 }
namespace Types { export type A = string; export interface B {} }
namespace Empty {}
export namespace M { interface I {} export const v: I = 2 }
log(N, M, typeof (globalThis as any).Types)`},
	{"namespace in a function and enum in a namespace", `
namespace N {
  export enum E { X = 2, Y }
  export const v = E.Y
  export namespace M { export const w = E.X }
  enum Hidden { Z = 1 }
  log(E, Hidden, Hidden.Z)
}
log(N)`},
	{"import equals", `
import fs = require("fs")
namespace Lib { export namespace Inner { export const v = 41 } }
import Alias = Lib.Inner
import Unused = Lib.Missing.Thing
log(fs.hello(), Alias.v)
namespace U { export import I = Lib.Inner; import J = Lib.Inner; export const k = I.v + J.v }
log(U)`},
	{"exported import equals", `
export import dep = require("dep")
export namespace L { export const v = 1 }
export import V = L.v
log(dep.name, V)`},
	{"export assignment", `
export = { build: () => answer }
const answer = 42
log("module is assigned last", module.exports.build)`},
	{"parameter properties", `
class P {
  other = "o"
  constructor(private a: number, public readonly b = a + 1, protected c?: string, d = 0) { log("ctor", this.a, this.b, d) }
}
log(new P(1), Object.keys(new P(2, 3, "x")))`},
	{"parameter properties with inheritance", `
class Base { constructor(x) { log("base", x, Object.keys(this)) } set v(n) { log("setter", n) } }
class D extends Base {
  w = this.v
  constructor(public v, readonly y = 2) {
    const q = v + 1
    super(q)
    log("after", this.v, this.y)
  }
}
log(new D(10))
export default class { constructor(protected z = 1) {} }
const K = class { constructor(override q) {} }
log(new K(5))`},
	{"parameter properties and field order", `
class F { x = this.a; y; static s = 1; constructor(public a: number) { "use strict" } m() {} }
log(new F(3), Object.keys(new F(4)))
class Nested { constructor(public n: number) { class Inner { constructor(public m = n * 2) {} } log(new Inner()) } }
log(new Nested(2))
class Over { constructor(public a: string); constructor(public a: any) {} }
log(new Over("a"))`},
	{"assertions and optional chains", `
const o: any = { a: { b: () => 1 } }
log((o?.a as any).b(), o!.a!.b(), (<any>o).a.b(), o?.a satisfies object ? 1 : 2)
let v: number = 1; (v as number) = 2; v! += 1; log(v)
const n: any = null
attempt(() => (n?.x)!.y)
log(n?.x!.y)`},
}

// Constructs the direct parse does not lower must reach esbuild, never be
// lowered differently.
func TestLoweringLeftToEsbuild(t *testing.T) {
	cases := map[string]string{
		"decorator":                    "class A { @dec m() {} }",
		"auto-accessor":                "class A { accessor f = 1 }",
		"shadowed enum name":           "enum E { A }\nconst f = (E: any) => E.A",
		"same enum name twice":         "function f() { enum E { A } }\nfunction g() { enum E { B } }",
		"shadowed namespace export":    "namespace N { export const a = 1; export const f = (a: number) => a }",
		"destructured export":          "namespace N { export const { a } = o }",
		"declared export":              "namespace N { export declare const a: number; export const b = a }",
		"namespace across parents":     "namespace A { export namespace B { export const x = 1 } }\nnamespace A.B { export const y = x }",
		"enum through its namespace":   "namespace N { export enum E { X } }\nlog(N.E.X)",
		"enum in another block":        "namespace N { export enum E { X } }\nnamespace N { log(E.X) }",
		"super called twice":           "class A extends B { constructor(public x) { if (x) super(1); else super(2) } }",
		"super inside try":             "class A extends B { constructor(public x) { try { super() } finally {} } }",
		"enum default in a pattern":    "enum E { A }\nconst { a = E.A } = o",
		"namespace export in pattern":  "namespace N { export const a = 1; const { b = a } = o }",
		"enum in a switch case":        "switch (x) { case 1: enum E { A } }",
		"logical constant in enum":     "enum E { A = 1 || 2 }",
		"string plus number":           "enum E { A = 'a' + 1 }",
		"export assignment and export": "export = a\nexport const b = 1",
		"alias of an alias":            "namespace N { export const v = 1 }\nimport A = N\nimport B = A.v\nlog(B)",
		"this in a namespace":          "namespace N { export const a = this }",
		"this at the top of a module":  "export const a = () => this",
	}
	for name, src := range cases {
		if _, reason := parseDirect("case.ts", src, Options{}); reason == "" {
			t.Errorf("%s: %q was parsed directly", name, src)
		}
	}
}

func TestDirectLoweringMatchesEsbuild(t *testing.T) {
	for _, tc := range loweringCases {
		t.Run(tc.name, func(t *testing.T) {
			prog, reason := parseDirect("case.ts", tc.src, Options{})
			if reason != "" {
				t.Fatalf("not parsed directly: %s", reason)
			}
			res, err := Strip("case.ts", tc.src, Options{})
			if err != nil {
				t.Fatalf("esbuild: %v", err)
			}
			lowered := astprint.Print(prog)
			got, want := execute(t, lowered), execute(t, res.Code)
			if got != want {
				t.Errorf("results differ\ndirect:\n%s\nesbuild:\n%s\nlowered:\n%s\nstripped:\n%s", got, want, lowered, res.Code)
			}
		})
	}
}
