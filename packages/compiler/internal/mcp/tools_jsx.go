package mcp

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
	"unicode/utf8"

	"github.com/kratejs/krate/packages/compiler/internal/jsxedit"
)

// Tools that read and edit one JSX element at a source location (the
// line:col of data-krate-src in a dev build with source locations). They
// serve visual editors; agents edit code with edit_file, so the core
// profile does not list them.

func (s *Service) registerJSXTools(srv *Server) {
	loc := func(desc string) map[string]any {
		return objSchema(map[string]any{
			"line": numSchema("1-based line"),
			"col":  numSchema("1-based column in UTF-16 units"),
		}, "line", "col")
	}
	s.reg(srv, Tool{
		Name: "jsx_inspect",
		Description: "Describe the JSX element whose opening tag starts at file:line:col (the location data-krate-src gives in `krate dev` with source locations): " +
			"tag, attributes (kind string|expression|spread|boolean, text, range), className tokens, style object entries, children (element|text|expression with ranges and locations), " +
			"whether it sits in a .map callback or a conditional, its parent and siblings, the enclosing component and the file's imports. Ranges carry line, col and byte offset.",
		InputSchema: objSchema(map[string]any{
			"file": strSchema("Project-relative source file, e.g. src/pages/index.tsx"),
			"line": numSchema("1-based line of the opening tag's `<`"),
			"col":  numSchema("1-based column (UTF-16 units) of the opening tag's `<`"),
		}, "file", "line", "col"),
		Annotations: readOnlyAnnotations("Inspect JSX Element"),
		Handler:     s.toolJSXInspect,
	})
	opSchema := map[string]any{
		"type": "object",
		"properties": map[string]any{
			"op":       enumSchema("Operation", "setAttr", "removeAttr", "setClass", "setStyle", "setText", "move", "remove", "insert", "extractComponent"),
			"name":     strSchema("setAttr/removeAttr: attribute name; extractComponent: the new component's PascalCase name"),
			"value":    objOnlySchema(`setAttr: {"string": "text"} or {"expression": "js source"}`),
			"add":      map[string]any{"type": "array", "items": map[string]any{"type": "string"}, "description": "setClass: class names to add"},
			"remove":   map[string]any{"type": "array", "items": map[string]any{"type": "string"}, "description": "setClass: class names to remove; setStyle: properties to remove"},
			"set":      objOnlySchema(`setStyle: {"camelCaseProperty": "value"} (string values)`),
			"index":    numSchema("setText: index of a text child (see jsx_inspect children)"),
			"text":     strSchema("setText: the new text (JSX special characters are escaped)"),
			"before":   loc("move: put the element before this sibling"),
			"after":    loc("move: put the element after this sibling"),
			"position": enumSchema("insert: where the jsx goes", "firstChild", "lastChild", "before", "after"),
			"jsx":      strSchema("insert: JSX source to insert"),
			"imports": map[string]any{"type": "array", "description": "insert: imports to merge. Give only from for a side-effect import such as CSS. Conflicting local names are refused", "items": objSchema(map[string]any{
				"from":    strSchema("Module specifier"),
				"names":   map[string]any{"type": "array", "items": map[string]any{"type": "string"}},
				"default": strSchema("Default import name"),
			}, "from")},
			"path": strSchema("extractComponent: project-relative .tsx/.jsx file for the new component"),
		},
		"required": []string{"op"},
	}
	s.reg(srv, Tool{
		Name: "jsx_edit",
		Description: "Edit the JSX element whose opening tag starts at file:line:col. ops run in order and all or nothing: setAttr, removeAttr, setClass (string-literal className/class), " +
			"setStyle (literal style object, created when absent), setText (a static text child), move (before/after a sibling in the same parent; not inside .map), remove, " +
			"insert (firstChild|lastChild|before|after, with imports merged) and extractComponent (a self-contained subtree into a new file). Locations in ops refer to the file before the edit. " +
			"Only the changed spans are rewritten and the result is re-parsed. Returns a unified diff unless apply=true; undo reverts an applied edit.",
		InputSchema: objSchema(map[string]any{
			"file":           strSchema("Project-relative source file, e.g. src/pages/index.tsx"),
			"line":           numSchema("1-based line of the opening tag's `<`"),
			"col":            numSchema("1-based column (UTF-16 units) of the opening tag's `<`"),
			"ops":            map[string]any{"type": "array", "items": opSchema, "description": "Operations, applied in order"},
			"apply":          boolSchema("Write the edit (default false: dry-run)"),
			"includeSources": boolSchema("Dry runs only: include the exact proposed source text keyed by project-relative path"),
			"expectedSha256": strSchema("Optional SHA-256 of the file as you read it; refuses the edit when it changed"),
		}, "file", "line", "col", "ops"),
		Annotations: destructiveToolAnnotations("Edit JSX Element"),
		Handler:     s.toolJSXEdit,
	})
	s.reg(srv, Tool{
		Name: "list_components",
		Description: "List the components the project's source files export: file, export name, location, props read from a TypeScript type or interface of the file " +
			"(name, type text, optional, and options for a union of string literals), and how many JSX usages the project has.",
		InputSchema: objSchema(map[string]any{
			"query": strSchema("Case-insensitive substring of the component name or file (optional)"),
			"pages": boolSchema("Include page and layout files under the pages directory (default false)"),
		}),
		Annotations: readOnlyAnnotations("List Components"),
		Handler:     s.toolListComponents,
	})
}

// jsxLocation reads file, line and col.
func jsxLocation(args map[string]any) (string, int, int, string) {
	file := argString(args, "file")
	if file == "" {
		file = argString(args, "path")
	}
	line, col := argInt(args, "line", 0), argInt(args, "col", 0)
	if file == "" || line <= 0 || col <= 0 {
		return "", 0, 0, "provide file, line and col (1-based; the location of the opening tag's `<`, as data-krate-src gives it)"
	}
	return file, line, col, ""
}

func (s *Service) toolJSXInspect(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	file, line, col, msg := jsxLocation(args)
	if msg != "" {
		return ErrorResult(msg), nil
	}
	abs, rel, err := s.resolveProjectPath(file)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	if s.policy != nil && s.policy.denied(rel) {
		return ErrorResult("refusing to read " + rel + ": it " + s.policy.deniedReason(rel)), nil
	}
	data, err := os.ReadFile(abs)
	if err != nil {
		if os.IsNotExist(err) {
			return ErrorResult("file not found: " + rel), nil
		}
		return ErrorResult("reading " + rel + ": " + err.Error()), nil
	}
	f, err := jsxedit.Parse(rel, string(data))
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	in, err := jsxedit.Inspect(f, line, col)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	return JSONResult(struct {
		*jsxedit.Inspection
		Sha256 string `json:"sha256"`
	}{in, hashString(string(data))})
}

func (s *Service) toolJSXEdit(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	file, line, col, msg := jsxLocation(args)
	if msg != "" {
		return ErrorResult(msg), nil
	}
	ops, err := jsxedit.DecodeOps(args["ops"])
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	apply := argBool(args, "apply", false)
	expected := argString(args, "expectedSha256")
	abs, rel, err := s.resolveEditTarget(file)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	data, err := os.ReadFile(abs)
	if err != nil {
		if os.IsNotExist(err) {
			return ErrorResult("file not found: " + rel), nil
		}
		return ErrorResult("reading " + rel + ": " + err.Error()), nil
	}
	if expected != "" && hashString(string(data)) != expected {
		return ErrorResult(rel + " changed since it was read; refresh and retry"), nil
	}
	env := jsxedit.Env{Exists: func(p string) bool {
		a, _, err := s.resolveProjectPath(p)
		if err != nil {
			return true
		}
		_, statErr := os.Stat(a)
		return statErr == nil
	}}
	res, err := jsxedit.Edit(rel, string(data), line, col, ops, env)
	if err != nil {
		return ErrorResult(err.Error()), nil
	}
	tx := newFileTransaction(s)
	for _, p := range res.Order {
		pabs, prel := abs, rel
		want := expected
		if p != rel {
			if pabs, prel, err = s.resolveEditTarget(p); err != nil {
				return ErrorResult(err.Error()), nil
			}
			want = ""
		}
		if err := tx.stageWrite(pabs, prel, res.Files[p], want); err != nil {
			return ErrorResult(err.Error()), nil
		}
	}
	diff := tx.diff()
	out := map[string]any{"applied": false, "files": res.Order, "diff": diff}
	if !apply && argBool(args, "includeSources", false) {
		if tx.count() > tx.maxBatchFiles() {
			return ErrorResult(fmt.Sprintf("the edit needs %d files, above this project's limit of %d", tx.count(), tx.maxBatchFiles())), nil
		}
		if int64(len(data)) > tx.maxFileBytes() {
			return ErrorResult(fmt.Sprintf("%s is too large to preview (limit %d bytes)", rel, tx.maxFileBytes())), nil
		}
		// Return text only after every target has passed the write guards.
		// Never let JSON or the transport redactor silently rewrite a plan.
		for _, p := range res.Order {
			if !utf8.ValidString(res.Files[p]) {
				return ErrorResult(p + " cannot be returned as UTF-8 source"), nil
			}
		}
		var wire bytes.Buffer
		enc := json.NewEncoder(&wire)
		enc.SetEscapeHTML(false)
		if err := enc.Encode(res.Files); err != nil || s.redact(wire.String()) != wire.String() {
			return ErrorResult("the proposed source contains protected text and cannot be returned exactly"), nil
		}
		out["sources"] = res.Files
	}
	if res.Loc != nil {
		out["loc"] = res.Loc
	}
	text := "Dry run (apply: true to write).\n\n" + diff
	if apply {
		if err := tx.commit(); err != nil {
			return ErrorResult(err.Error()), nil
		}
		out["applied"] = true
		out["transaction"] = tx.id
		text = fmt.Sprintf("Applied the JSX edit (%d file(s)); undo reverts it.\n\n%s", tx.count(), diff)
	}
	if res.Loc != nil {
		text += fmt.Sprintf("\nThe element now starts at %s:%d:%d.", rel, res.Loc.Line, res.Loc.Col)
	}
	return ToolResult{Content: []Content{TextContent(text)}, Structured: out}, nil
}

func (s *Service) toolListComponents(ctx context.Context, args map[string]any) (ToolResult, *rpcError) {
	query := strings.ToLower(argString(args, "query"))
	withPages := argBool(args, "pages", false)
	pagesRel := ""
	if s.cfg != nil && s.cfg.PagesDir != "" {
		pagesRel = s.relToRoot(s.cfg.PagesDir)
	}
	outRel := ""
	if s.cfg != nil && s.cfg.OutDir != "" {
		outRel = s.relToRoot(s.cfg.OutDir)
	}
	files := map[string]string{}
	for _, rel := range s.moduleFiles() {
		switch path.Ext(rel) {
		case ".tsx", ".jsx":
		default:
			continue
		}
		if outRel != "" && outRel != "." && (rel == outRel || strings.HasPrefix(rel, outRel+"/")) {
			continue
		}
		data, err := os.ReadFile(filepath.Join(s.root, filepath.FromSlash(rel)))
		if err != nil || len(data) > defaultMaxFileBytes {
			continue
		}
		files[rel] = string(data)
	}
	resolve := func(from, spec string) string {
		_, r := s.resolveImport(from, spec)
		if _, ok := files[r]; ok {
			return r
		}
		return ""
	}
	all := jsxedit.Components(files, resolve)
	type row struct {
		jsxedit.ComponentInfo
		Page bool `json:"page,omitempty"`
	}
	list := []row{}
	for _, c := range all {
		page := pagesRel != "" && pagesRel != "." && strings.HasPrefix(c.File, pagesRel+"/")
		if page && !withPages {
			continue
		}
		if query != "" && !strings.Contains(strings.ToLower(c.Name), query) && !strings.Contains(strings.ToLower(c.File), query) {
			continue
		}
		list = append(list, row{c, page})
	}
	sort.SliceStable(list, func(i, j int) bool {
		if list[i].File != list[j].File {
			return list[i].File < list[j].File
		}
		return list[i].Loc.Offset < list[j].Loc.Offset
	})
	return JSONResult(map[string]any{"components": list, "count": len(list)})
}
