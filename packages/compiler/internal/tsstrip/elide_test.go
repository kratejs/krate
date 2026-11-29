package tsstrip

import (
	"sort"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
)

// importsOf lists the import declarations of prog as "source: bindings".
func importsOf(prog *ast.Program) []string {
	var out []string
	for _, stmt := range prog.Body {
		imp, ok := stmt.(*ast.ImportStmt)
		if !ok {
			continue
		}
		var names []string
		if imp.Default != "" {
			names = append(names, imp.Default)
		}
		if imp.Namespace != "" {
			names = append(names, "* as "+imp.Namespace)
		}
		for _, n := range imp.Named {
			names = append(names, n.Local)
		}
		sort.Strings(names)
		out = append(out, strings.Trim(imp.Source, "\"'")+": "+strings.Join(names, ","))
	}
	return out
}

func TestParseElidesTypeOnlyImports(t *testing.T) {
	cases := []struct {
		name, path, src string
		want            []string
	}{
		{
			name: "annotation only",
			path: "page.tsx",
			src: "import { Meta } from '@krate/runtime/server'\n" +
				"export const metadata: Meta = { title: 'Hi' }\n" +
				"export default function Page() { return <h1>hi</h1> }\n",
			want: nil,
		},
		{
			name: "mixed value and type bindings",
			path: "form.tsx",
			src: "import { saveRow, RowState } from './actions'\n" +
				"const initial: RowState = { ok: false }\n" +
				"export default function Form() { return <form action={saveRow}>{String(initial.ok)}</form> }\n",
			want: []string{"./actions: saveRow"},
		},
		{
			name: "generic argument and interface",
			path: "shell.tsx",
			src: "import Widget, { WidgetProps, Slot } from './widget'\n" +
				"interface Props { inner: WidgetProps<Slot> }\n" +
				"export default function Shell(p: Props) { return <Widget {...p.inner} /> }\n",
			want: []string{"./widget: Widget"},
		},
		{
			name: "value use in JSX, template and shorthand",
			path: "a.tsx",
			src: "import { A, b, c } from './x'\n" +
				"export const v = { c, t: `${b}` }\n" +
				"export const E = () => <A />\n",
			want: []string{"./x: A,b,c"},
		},
		{
			name: "never mentioned names and side-effect imports stay",
			path: "m.ts",
			src: "import { unused } from './u'\n" +
				"import './side'\n" +
				"export const x = 1\n",
			want: []string{"./u: unused", "./side: "},
		},
		{
			name: "namespace used only in types",
			path: "m.ts",
			src: "import * as T from './types'\n" +
				"import * as V from './values'\n" +
				"export const x: T.Row = V.make()\n",
			want: []string{"./values: * as V"},
		},
		{
			name: "React kept for JSX",
			path: "c.tsx",
			src: "import React from 'react'\n" +
				"export const C: React.FC = () => <div />\n",
			want: []string{"react: React"},
		},
		{
			name: "dynamic import and import.meta are not declarations",
			path: "m.ts",
			src: "import { Loader, Row } from './l'\n" +
				"export const p = import('./y').then(() => Loader)\n" +
				"export const u = import.meta.url\n" +
				"export let r: Row\n",
			want: []string{"./l: Loader"},
		},
		{
			name: "plain JS is untouched",
			path: "m.js",
			src: "import { A } from './a'\n" +
				"// A is only named in this comment\n",
			want: []string{"./a: A"},
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			prog, errs := Parse(tc.path, tc.src, Options{})
			if len(errs) > 0 {
				t.Fatalf("Parse: %v", errs)
			}
			got := importsOf(prog)
			if strings.Join(got, "|") != strings.Join(tc.want, "|") {
				t.Errorf("imports = %q, want %q", got, tc.want)
			}
		})
	}
}
