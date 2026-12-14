package jseval

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// react and react-dom resolve to the same compat module. A package that
// imports react first and then findDOMNode from react-dom (react-resize-
// detector) must still see react-dom's export surface: esbuild keeps one
// module per path and namespace, so the react facade answered both.
func TestReactDOMFacadeAfterReact(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	files := map[string]string{
		"rt/react.js":                  "export const version = 'compat';\nexport function createPortal() { return null; }\n",
		"rt/hints.js":                  "export function findDOMNode() { throw new Error('removed-mark'); }\nexport const render = findDOMNode, hydrate = findDOMNode, unmountComponentAtNode = findDOMNode;\n",
		"node_modules/legacy/index.js": "import * as React from 'react';\nimport { findDOMNode } from 'react-dom';\nexport function info() { try { findDOMNode(null); } catch (e) { return React.version + ':' + e.message; } }\n",
	}
	for rel, src := range files {
		p := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(src), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	compat := filepath.Join(dir, "rt", "react.js")
	out, err := Eval(Options{
		Source:     "import { info } from 'legacy';\nglobalThis.__krateEvalResult = info();\n",
		ResolveDir: dir,
		ResolveImport: func(importer, spec string) (string, bool) {
			if spec == "react" || spec == "react-dom" {
				return compat, true
			}
			return "", false
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(out), "compat:removed-mark") {
		t.Fatalf("unexpected result %s", out)
	}
}

// Older @krate/runtime installs ship hints.js without the React 19 removal-hint
// exports (findDOMNode, render, hydrate, unmountComponentAtNode). Importing
// react-dom must still bundle cleanly instead of failing with a missing-export
// error.
func TestReactDOMFacadeWithOlderHints(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	files := map[string]string{
		"rt/react.js":               "export const version = 'compat-old';\nexport function createPortal() { return null; }\n",
		"rt/hints.js":               "export function flushSync(fn) { return fn(); }\n",
		"node_modules/pkg/index.js": "import ReactDOM from 'react-dom';\nexport function ver() { return ReactDOM.version; }\n",
	}
	for rel, src := range files {
		p := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(src), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	compat := filepath.Join(dir, "rt", "react.js")
	out, err := Eval(Options{
		Source:     "import { ver } from 'pkg';\nglobalThis.__krateEvalResult = ver();\n",
		ResolveDir: dir,
		ResolveImport: func(importer, spec string) (string, bool) {
			if spec == "react" || spec == "react-dom" {
				return compat, true
			}
			return "", false
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(out), "compat-old") {
		t.Fatalf("unexpected result %s", out)
	}
}
