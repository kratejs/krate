package jsvalue

import (
	"strings"
	"testing"
)

// esbuildHelpers is the shape of esbuild's object spread and rest helpers.
const esbuildHelpers = `
var __defProp = Object.defineProperty;
var __getOwnPropSymbols = Object.getOwnPropertySymbols;
var __hasOwnProp = Object.prototype.hasOwnProperty;
var __propIsEnum = Object.prototype.propertyIsEnumerable;
var __defNormalProp = (obj, key, value) => key in obj ? __defProp(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;
var __spreadValues = (a, b) => {
  for (var prop in b || (b = {}))
    if (__hasOwnProp.call(b, prop))
      __defNormalProp(a, prop, b[prop]);
  if (__getOwnPropSymbols)
    for (var prop of __getOwnPropSymbols(b)) {
      if (__propIsEnum.call(b, prop))
        __defNormalProp(a, prop, b[prop]);
    }
  return a;
};
var __objRest = (source, exclude) => {
  var target = {};
  for (var prop in source)
    if (__hasOwnProp.call(source, prop) && exclude.indexOf(prop) < 0)
      target[prop] = source[prop];
  if (source != null && __getOwnPropSymbols)
    for (var prop of __getOwnPropSymbols(source)) {
      if (exclude.indexOf(prop) < 0 && __propIsEnum.call(source, prop))
        target[prop] = source[prop];
    }
  return target;
};
`

func TestObjectPrototypeBorrowedMethods(t *testing.T) {
	cases := []struct{ name, body, want string }{
		{"hasOwnProperty.call", `const h = Object.prototype.hasOwnProperty; return [h.call({ a: 1 }, "a"), h.call({ a: 1 }, "b"), h.call([1], 0), h.call([1], 1), h.call("ab", "length")];`, `[true,false,true,false,true]`},
		{"hasOwnProperty.apply", `return Object.prototype.hasOwnProperty.apply({ a: 1 }, ["a"]);`, `true`},
		{"propertyIsEnumerable.call", `const e = Object.prototype.propertyIsEnumerable; return [e.call({ a: 1 }, "a"), e.call([1], "length"), e.call([1], "0")];`, `[true,false,true]`},
		{"getOwnPropertySymbols", `return Object.getOwnPropertySymbols({ a: 1 });`, `[]`},
		{"spreadValues", esbuildHelpers + `return __spreadValues({ x: 0 }, { a: 1, b: 2 });`, `{x:0,a:1,b:2}`},
		{"objRest", esbuildHelpers + `return __objRest({ src: "s", a: 1, b: 2 }, ["src"]);`, `{a:1,b:2}`},
		{"delete in a callback", `const o = Object.assign({}, { a: 1, b: 2, c: 3 }); ["a", "c"].forEach((k) => { delete o[k]; }); return o;`, `{b:2}`},
		{"assign in a callback", `const o = {}; Object.entries({ a: 1, b: 2 }).forEach(([k, v]) => { o["data-" + k] = v; }); return o;`, `{'data-a':1,'data-b':2}`},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := runBody(t, tc.body, nil)
			src, ok := JSSource(got)
			if !ok || strings.ReplaceAll(src, " ", "") != tc.want {
				t.Fatalf("got %v (%q), want %s", got.Reason(), src, tc.want)
			}
		})
	}
}

func TestObjectPrototypeNeedsReceiver(t *testing.T) {
	for _, body := range []string{
		`return Object.prototype.hasOwnProperty("a");`,
		`return Object.prototype.hasOwnProperty.call(null, "a");`,
		`return Object.prototype.toString.call([]);`,
	} {
		if got := runBody(t, body, nil); !got.IsUnsupported() {
			t.Fatalf("%s: want unsupported, got %v", body, got)
		}
	}
}

// Without InPlace, delete changes only an object the code built itself.
func TestDeleteWithoutInPlace(t *testing.T) {
	noInPlace := func(in *Interp) { in.InPlace = false }
	omit := `const omit = (obj, keys) => { const r = Object.assign({}, obj); keys.forEach((k) => { delete r[k]; }); return r; };`
	got := runBody(t, omit+`return omit({ a: 1, body: "b", _id: "1" }, ["body", "_id"]);`, noInPlace)
	if src, _ := JSSource(got); strings.ReplaceAll(src, " ", "") != `{a:1}` {
		t.Fatalf("omit: got %v (%q)", got.Reason(), src)
	}
	shared := NewObject()
	shared.Set("a", Number(1))
	got = runBody(t, `delete shared.a; return shared;`, func(in *Interp) {
		in.InPlace = false
		in.Hooks.Ident = func(name string) (Value, bool) {
			if name == "shared" {
				return shared, true
			}
			return Value{}, false
		}
	})
	if !got.IsUnsupported() {
		t.Fatalf("delete on a shared value should be unsupported, got %v", got)
	}
	if _, ok := shared.Get("a"); !ok {
		t.Fatal("shared value was changed")
	}
}
