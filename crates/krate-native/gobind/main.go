// Command gobind reads the Go host code of a native app with the type checker of
// Go, and writes what connects it to the UI: a package for the host that
// registers the functions, streams and signals, a stub module for the UI and its
// declarations.
//
// krate carries this source and builds it with the user's own toolchain. It
// takes a request as JSON on stdin and answers with JSON on stdout.
package main

import (
	"encoding/json"
	"fmt"
	"os"
)

type request struct {
	// Root is the project; OutDir is where the files go.
	Root    string   `json:"root"`
	OutDir  string   `json:"outDir"`
	Imports []Import `json:"imports"`
}

type response struct {
	Glue        []Glue       `json:"glue,omitempty"`
	Modules     []Module     `json:"modules,omitempty"`
	Areas       []string     `json:"areas,omitempty"`
	Diagnostics []Diagnostic `json:"diagnostics,omitempty"`
}

// Diagnostic is a mistake in the code of the app.
type Diagnostic struct {
	File    string `json:"file,omitempty"`
	Line    int    `json:"line,omitempty"`
	Col     int    `json:"col,omitempty"`
	Message string `json:"message"`
	Hint    string `json:"hint,omitempty"`
	Source  string `json:"source,omitempty"`
	Code    string `json:"code,omitempty"`
}

const (
	codeGoBindSignature = "KR7180"
	codeGoBindType      = "KR7181"
	codeGoBindLoad      = "KR7182"
	codeGoBindImport    = "KR7183"
	codeGoBindMarshaler = "KR7184"
	codeGoBindModule    = "KR7185"
	codeBakePlacement   = "KR7244"
)

func newDiagnostic(file string, line, col int, message, hint, source string) Diagnostic {
	return Diagnostic{File: file, Line: line, Col: col, Message: message, Hint: hint, Source: source}
}

func (d Diagnostic) with(code string) Diagnostic {
	d.Code = code
	return d
}

func main() {
	if err := answer(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func answer() error {
	var q request
	if err := json.NewDecoder(os.Stdin).Decode(&q); err != nil {
		return fmt.Errorf("reading the request: %w", err)
	}
	res, diags, err := generate(q.Root, q.Imports, q.OutDir)
	if err != nil {
		return err
	}
	out := response{Diagnostics: diags}
	if res != nil {
		out.Glue, out.Modules, out.Areas = res.Glue, res.Modules, res.Areas
	}
	return json.NewEncoder(os.Stdout).Encode(out)
}
