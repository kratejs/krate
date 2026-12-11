// Package tsstrip parses TypeScript page and component sources.
//
// Krate's parser reads TypeScript directly: it checks type syntax against the
// grammar esbuild uses, leaves it out of the tree and lowers the constructs
// that have runtime meaning. A file it cannot reproduce faithfully (a parse
// error, decorators, a Define substitution, tsconfig settings that change
// class fields) is stripped by esbuild first instead, with JSX preserved, and
// parsed as JavaScript.
//
// esbuild reprints the code, so positions change. Parse maps every AST
// position and parser diagnostic back to the original source through the
// source map esbuild emits, and esbuild's own syntax errors are reported as
// diag.Diagnostics against the original file.
package tsstrip

import (
	"crypto/sha256"
	"encoding/json"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"unicode/utf8"

	"github.com/evanw/esbuild/pkg/api"
	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

// Options carries the project tsconfig compilerOptions that change how esbuild
// lowers TypeScript. The zero value matches TypeScript's defaults for an
// ESNext target (standard decorators, define semantics for class fields).
type Options struct {
	ExperimentalDecorators  bool
	UseDefineForClassFields *bool
	// Define replaces global identifiers and member chains with constant JS
	// expressions (import.meta.env.MODE, process.env.KRATE_PUBLIC_X).
	Define map[string]string
}

// defineKey is a stable encoding of Define for the strip cache.
func (o Options) defineKey() string {
	if len(o.Define) == 0 {
		return ""
	}
	keys := make([]string, 0, len(o.Define))
	for k := range o.Define {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	var b strings.Builder
	for _, k := range keys {
		b.WriteString(k)
		b.WriteByte('=')
		b.WriteString(o.Define[k])
		b.WriteByte(0)
	}
	return b.String()
}

func (o Options) tsconfigRaw() string {
	co := map[string]any{
		// Keep every value import, even one only referenced from JSX or by
		// Krate's own rewrites; only `import type` and inline `type`
		// specifiers are removed.
		"verbatimModuleSyntax": true,
	}
	if o.ExperimentalDecorators {
		co["experimentalDecorators"] = true
	}
	if o.UseDefineForClassFields != nil {
		co["useDefineForClassFields"] = *o.UseDefineForClassFields
	}
	b, _ := json.Marshal(map[string]any{"compilerOptions": co})
	return string(b)
}

// Applies reports whether path is a TypeScript source that Strip handles.
func Applies(path string) bool {
	switch strings.ToLower(filepath.Ext(path)) {
	case ".ts", ".tsx", ".mts", ".cts":
		return true
	}
	return false
}

func loaderFor(path string) api.Loader {
	if !Applies(path) {
		return api.LoaderJSX
	}
	if strings.EqualFold(filepath.Ext(path), ".tsx") {
		return api.LoaderTSX
	}
	return api.LoaderTS
}

// utf8BOM is the byte-order mark esbuild drops before parsing.
const utf8BOM = "\xef\xbb\xbf"

// Result is the stripped code plus what is needed to map positions in it back
// to the original source. A Result is immutable and safe for concurrent use.
type Result struct {
	// Code is plain JS (+ JSX for .tsx inputs).
	Code string

	path string
	gen  *textIndex
	orig *textIndex // original source without a leading BOM
	full *textIndex // original source as given
	bom  bool
	sm   *sourceMap
}

// Error reports esbuild syntax errors as Krate diagnostics.
type Error struct {
	Diags []diag.Diagnostic
}

func (e *Error) Error() string { return diag.FormatDiagnostics(e.Unwrap()) }

// Unwrap exposes each diagnostic so build error reporting can pick them up.
func (e *Error) Unwrap() []error {
	out := make([]error, len(e.Diags))
	for i, d := range e.Diags {
		out[i] = d
	}
	return out
}

type cacheEntry struct {
	res *Result
	err *Error
}

// maxCacheEntries bounds the process-wide cache; the dev watcher keeps one
// process alive across many rebuilds and edits.
const maxCacheEntries = 2048

var (
	cacheMu sync.Mutex
	cache   = map[[32]byte]cacheEntry{}
)

func cacheKey(path, src string, opts Options) [32]byte {
	h := sha256.New()
	h.Write([]byte(path))
	h.Write([]byte{0})
	h.Write([]byte(opts.tsconfigRaw()))
	h.Write([]byte{0})
	h.Write([]byte(opts.defineKey()))
	h.Write([]byte{0})
	h.Write([]byte(src))
	var k [32]byte
	copy(k[:], h.Sum(nil))
	return k
}

// Strip removes TypeScript syntax from src. Results are cached by content, so
// stripping the same file repeatedly (several pages importing one component,
// dev rebuilds) costs one esbuild transform.
func Strip(path, src string, opts Options) (*Result, error) {
	key := cacheKey(path, src, opts)
	cacheMu.Lock()
	e, ok := cache[key]
	cacheMu.Unlock()
	if !ok {
		e = strip(path, src, opts)
		cacheMu.Lock()
		if len(cache) >= maxCacheEntries {
			for k := range cache {
				delete(cache, k)
				if len(cache) < maxCacheEntries/2 {
					break
				}
			}
		}
		cache[key] = e
		cacheMu.Unlock()
	}
	if e.err != nil {
		return nil, e.err
	}
	return e.res, nil
}

func strip(path, src string, opts Options) cacheEntry {
	body := src
	bom := strings.HasPrefix(src, utf8BOM)
	if bom {
		body = src[len(utf8BOM):]
	}
	r := api.Transform(body, api.TransformOptions{
		Loader: loaderFor(path),
		JSX:    api.JSXPreserve,
		Target: api.ESNext,
		// Krate's parser has no decorator syntax, so standard (TC39)
		// decorators are lowered like TypeScript's own emit; nothing else is.
		Supported:      map[string]bool{"decorators": false},
		Format:         api.FormatDefault,
		Charset:        api.CharsetUTF8,
		LegalComments:  api.LegalCommentsInline,
		Sourcemap:      api.SourceMapExternal,
		SourcesContent: api.SourcesContentExclude,
		Sourcefile:     path,
		TsconfigRaw:    opts.tsconfigRaw(),
		Define:         opts.Define,
		LogLevel:       api.LogLevelSilent,
	})
	full := newTextIndex(src)
	if len(r.Errors) > 0 {
		orig := newTextIndex(body)
		out := &Error{}
		for _, m := range r.Errors {
			out.Diags = append(out.Diags, messageDiag(path, m, orig, full, bom))
		}
		return cacheEntry{err: out}
	}
	var raw struct {
		Mappings string `json:"mappings"`
	}
	if err := json.Unmarshal(r.Map, &raw); err != nil {
		return cacheEntry{err: internalErr(path, err)}
	}
	sm, err := decodeMappings(raw.Mappings)
	if err != nil {
		return cacheEntry{err: internalErr(path, err)}
	}
	code := string(r.Code)
	return cacheEntry{res: &Result{
		Code: code,
		path: path,
		gen:  newTextIndex(code),
		orig: newTextIndex(body),
		full: full,
		bom:  bom,
		sm:   sm,
	}}
}

func internalErr(path string, err error) *Error {
	return &Error{Diags: []diag.Diagnostic{diag.New(path, 0, 0,
		"stripping TypeScript failed: "+err.Error(),
		"this is a Krate bug; please report it with the file that triggered it", "")}}
}

// messageDiag converts an esbuild error to a diagnostic at the original
// file:line:col (1-based rune column).
func messageDiag(path string, m api.Message, orig, full *textIndex, bom bool) diag.Diagnostic {
	// esbuild's own notes are the useful hint. When a note points elsewhere
	// ("The opening "p" tag is here:") the position is part of the hint, since
	// the diagnostic only carries the primary location.
	hint := ""
	for _, n := range m.Notes {
		if n.Text == "" {
			continue
		}
		hint = n.Text
		if n.Location != nil {
			line, col := locate(n.Location, orig, full, bom)
			hint = strings.TrimSuffix(hint, ":") + " (" + strconv.Itoa(line) + ":" + strconv.Itoa(col) + ")"
		}
		break
	}
	d := diag.New(path, 0, 0, m.Text, hint, "")
	if m.Location == nil {
		return d
	}
	line, col := locate(m.Location, orig, full, bom)
	d.Line, d.Col = line, col
	d.Source = full.line(line)
	return d
}

// locate maps an esbuild location in the stripped body to Krate's
// 1-based line and column in the original file.
func locate(loc *api.Location, orig, full *textIndex, bom bool) (line, col int) {
	// esbuild reports a 1-based line and a 0-based byte column.
	off := 0
	if ln := loc.Line - 1; ln >= 0 && ln < len(orig.es) {
		off = orig.es[ln] + loc.Column
		if off > len(orig.s) {
			off = len(orig.s)
		}
	} else {
		off = len(orig.s)
	}
	if bom {
		off += len(utf8BOM)
	}
	return full.kratePos(off)
}

// line returns the text of 1-based line n without its terminator.
func (t *textIndex) line(n int) string {
	if n < 1 || n > len(t.es) {
		return ""
	}
	end := len(t.s)
	if n < len(t.es) {
		end = t.es[n]
	}
	s := t.s[t.es[n-1]:end]
	s = strings.TrimSuffix(s, "\n")
	s = strings.TrimSuffix(s, "\r")
	s = strings.TrimSuffix(s, string(rune(0x2028)))
	return strings.TrimSuffix(s, string(rune(0x2029)))
}

// Pos maps a position in Code to the original source. line and col follow
// Krate's lexer convention (1-based line, 1-based column in UTF-16 code
// units) and name the start of a token; the result is the position of the
// matching character in the original. A zero position is returned unchanged.
func (r *Result) Pos(line, col int) (int, int) {
	if line <= 0 {
		return line, col
	}
	o := r.mapStart(r.gen.krateOffset(line, col))
	return r.full.kratePos(o)
}

// mapStart maps the byte offset of a token start in Code to a byte offset in
// the original source (including a leading BOM).
func (r *Result) mapStart(p int) int {
	var o int
	if p >= len(r.Code) {
		o = len(r.orig.s)
	} else {
		o = r.mapChar(p)
	}
	if r.bom {
		o += len(utf8BOM)
	}
	return o
}

// mapChar maps the byte offset of one character in Code to the original.
func (r *Result) mapChar(q int) int {
	gl, gc := r.gen.esPos(q)
	segLn, k, ok := r.sm.lookup(gl, gc)
	if !ok {
		return 0
	}
	seg := r.sm.lines[segLn][k]
	segGen := r.gen.esOffset(segLn, seg.genCol)
	segOrig := r.orig.esOffset(seg.origLn, seg.origCol)
	// esbuild places a statement's mapping before its indentation.
	if segOrig < len(r.orig.s) && !isSpace(r.orig.s[segOrig]) {
		for segGen < q && isSpace(r.Code[segGen]) {
			segGen++
		}
	}
	d := q - segGen
	if d <= 0 {
		// A mapping can be re-associated with a later token (esbuild maps an
		// `export` keyword to its declaration): if the original text at the
		// mapped position does not match, look for the token on that line.
		if w := wordAt(r.Code, q); w != "" && !strings.HasPrefix(r.orig.s[min(segOrig, len(r.orig.s)):], w) {
			if at := r.nearestOnLine(segOrig, w); at >= 0 {
				return at
			}
		}
		return segOrig
	}
	// Text esbuild printed verbatim (identifiers, JSX text, template chunks)
	// maps by byte distance, even across lines.
	if segOrig+d <= len(r.orig.s) && r.Code[segGen:q] == r.orig.s[segOrig:segOrig+d] {
		return segOrig + d
	}
	// Text esbuild inserted at the start of a segment (`/* @__PURE__ */ new`)
	// still ends like the original, so align from the following segment.
	if nseg, nLn, ok := r.sm.next(segLn, k); ok {
		nGen := r.gen.esOffset(nLn, nseg.genCol)
		nOrig := r.orig.esOffset(nseg.origLn, nseg.origCol)
		if tail := nGen - q; tail > 0 && nOrig-tail >= segOrig && r.Code[q:nGen] == r.orig.s[nOrig-tail:nOrig] {
			return nOrig - tail
		}
	}
	// A mapping can point past text esbuild kept but re-associated (an
	// `export` keyword mapped to its declaration): find the segment's text
	// on the original line, nearest to the mapped position.
	if segLn == gl {
		_, sz := utf8.DecodeRuneInString(r.Code[q:])
		w := r.Code[segGen : q+sz]
		oln, _ := r.orig.esPos(segOrig)
		ls := r.orig.es[oln]
		le := len(r.orig.s)
		if oln+1 < len(r.orig.es) {
			le = r.orig.es[oln+1]
		}
		best := -1
		for from := ls; from < le; {
			i := strings.Index(r.orig.s[from:le], w)
			if i < 0 {
				break
			}
			at := from + i
			if best < 0 || abs(at-segOrig) < abs(best-segOrig) {
				best = at
			}
			from = at + 1
		}
		if best >= 0 {
			return best + d
		}
	}
	if segLn == gl {
		_, sgc := r.gen.esPos(segGen)
		oln, ocol := r.orig.esPos(segOrig)
		return r.orig.esOffset(oln, ocol+(gc-sgc))
	}
	return segOrig
}

func isSpace(c byte) bool { return c == ' ' || c == '\t' }

// wordAt returns the identifier-like word starting at s[i], or "".
func wordAt(s string, i int) string {
	j := i
	for j < len(s) {
		c := s[j]
		if c == '_' || c == '$' || c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' {
			j++
			continue
		}
		break
	}
	return s[i:j]
}

// nearestOnLine returns the offset of the occurrence of w on the original
// line containing off that is closest to off, or -1.
func (r *Result) nearestOnLine(off int, w string) int {
	oln, _ := r.orig.esPos(min(off, len(r.orig.s)))
	ls := r.orig.es[oln]
	le := len(r.orig.s)
	if oln+1 < len(r.orig.es) {
		le = r.orig.es[oln+1]
	}
	best := -1
	for from := ls; from < le; {
		i := strings.Index(r.orig.s[from:le], w)
		if i < 0 {
			break
		}
		at := from + i
		if best < 0 || abs(at-off) < abs(best-off) {
			best = at
		}
		from = at + 1
	}
	return best
}

func abs(n int) int {
	if n < 0 {
		return -n
	}
	return n
}

// RemapProgram rewrites every ast.Pos reachable from prog from Code
// coordinates to original-source coordinates.
func (r *Result) RemapProgram(prog *ast.Program) {
	if prog == nil {
		return
	}
	remapPositions(prog, func(p ast.Pos) ast.Pos {
		off := p.Offset
		if off == 0 && (p.Line > 1 || p.Col > 1) {
			// A synthesized position without an offset.
			off = r.gen.krateOffset(p.Line, p.Col)
		}
		o := r.mapStart(off)
		l, c := r.full.kratePos(o)
		return ast.Pos{Line: l, Col: c, Offset: o}
	})
}

// RemapErrors maps parser diagnostics (raised against Code) back to the
// original source, replacing the quoted source line.
func (r *Result) RemapErrors(errs []error) []error {
	if len(errs) == 0 {
		return errs
	}
	out := make([]error, len(errs))
	for i, e := range errs {
		switch d := e.(type) {
		case diag.Diagnostic:
			out[i] = r.remapDiag(d)
		case *diag.Diagnostic:
			nd := r.remapDiag(*d)
			out[i] = &nd
		default:
			out[i] = e
		}
	}
	return out
}

func (r *Result) remapDiag(d diag.Diagnostic) diag.Diagnostic {
	if d.Line <= 0 {
		return d
	}
	d.Line, d.Col = r.Pos(d.Line, d.Col)
	d.Source = r.full.line(d.Line)
	return d
}

// Parse lexes and parses a page/component/module source for compilation. Tier
// decorators are removed and recorded on the declarations they mark.
// TypeScript sources are parsed directly, or stripped by esbuild first when
// the direct parse cannot reproduce it (see NeedsEsbuild); positions and
// parser diagnostics refer to the original either way, and a TypeScript syntax
// error returns a nil program and its diagnostics. Other paths are parsed
// as-is unless they use decorators, which only esbuild can lower.
func Parse(path, src string, opts Options) (*ast.Program, []error) {
	scan := scanTiers(path, src, opts)
	if scan != nil {
		if len(scan.errs) > 0 {
			return nil, scan.errs
		}
		src = scan.src
	}
	prog, errs := parseSource(path, src, opts)
	if scan != nil && prog != nil {
		scan.apply(prog)
	}
	return prog, errs
}

func parseSource(path, src string, opts Options) (*ast.Program, []error) {
	if !Applies(path) {
		// A JavaScript module that reads the environment goes through esbuild
		// too, so Define inlines its public values as it does in TypeScript.
		if definesEnv(src, opts) {
			if prog, errs, ok := parseStripped(path, src, opts); ok {
				return prog, errs
			}
		}
		p := parser.New(lexer.ForFile(path, src).Tokenize())
		p.Filename = path
		p.SetSource(src)
		prog := p.ParseProgram()
		if !usesDecorators(p.Errors()) {
			return prog, p.Errors()
		}
	} else if prog, reason := parseDirect(path, src, opts); reason == "" {
		return prog, nil
	}
	return parseViaEsbuild(path, src, opts)
}

// parseDirect parses a TypeScript source without esbuild. A non-empty reason
// says why the source has to be stripped instead; the program is then nil.
func parseDirect(path, src string, opts Options) (*ast.Program, string) {
	toks := lexer.ForFile(path, src).Tokenize()
	if reason := definesRead(src, toks, opts); reason != "" {
		return nil, reason
	}
	if opts.UseDefineForClassFields != nil && !*opts.UseDefineForClassFields {
		// esbuild moves field initializers into the constructor.
		for _, t := range toks {
			if t.Kind == lexer.Class_ {
				return nil, "useDefineForClassFields is false"
			}
		}
	}
	p := parser.New(toks)
	p.Filename = path
	p.SetSource(src)
	p.EnableTypeScript(path)
	prog := p.ParseProgram()
	if errs := p.Errors(); len(errs) > 0 {
		return nil, errs[0].Error()
	}
	if strings.Contains(src, "import") {
		names, jsx := p.ValueReferences()
		elideTypeOnlyImports(prog, path, src, &nameRefs{names: names, jsx: jsx})
	}
	return prog, ""
}

// definesRead reports the Define entry the code may read, which esbuild has
// to substitute. It errs on the side of substituting: every part of the name
// only has to be spelled by some word or computed member name in the code.
func definesRead(src string, toks []lexer.Token, opts Options) string {
	if len(opts.Define) == 0 {
		return ""
	}
	// Most files are ruled out by the text alone, unless escapes may spell a
	// name differently.
	possible := strings.Contains(src, `\u`) || strings.Contains(src, `\x`)
	seen := map[string]bool{}
	for key := range opts.Define {
		all := true
		for part := range strings.SplitSeq(key, ".") {
			found, ok := seen[part]
			if !ok {
				found = strings.Contains(src, part)
				seen[part] = found
			}
			all = all && found
		}
		possible = possible || all
	}
	if !possible {
		return ""
	}
	words := map[string]bool{}
	escapedMember := false
	for i, t := range toks {
		switch t.Kind {
		case lexer.String, lexer.TEMPLATE_END:
			if i > 0 && toks[i-1].Kind == lexer.LBRACKET && len(t.Value) > 1 {
				escapedMember = escapedMember || strings.Contains(t.Value, `\`)
				words[t.Value[1:len(t.Value)-1]] = true
			}
		case lexer.JSXText:
		default:
			words[t.Value] = true
		}
	}
	found := ""
	for key := range opts.Define {
		parts := strings.Split(key, ".")
		// An escaped member name may be any part after the first two.
		known := len(parts)
		if escapedMember {
			known = 1
			if len(parts) > 1 && parts[1] == "meta" {
				known = 2
			}
		}
		all := true
		for _, part := range parts[:known] {
			all = all && words[part]
		}
		if all && (found == "" || key < found) {
			found = key
		}
	}
	if found == "" {
		return ""
	}
	return "Define: " + found
}

// parseViaEsbuild strips src with esbuild and parses the result.
func parseViaEsbuild(path, src string, opts Options) (*ast.Program, []error) {
	res, err := Strip(path, src, opts)
	if err != nil {
		if se, ok := err.(*Error); ok {
			return nil, se.Unwrap()
		}
		return nil, []error{err}
	}
	toks := lexer.ForFile(path, res.Code).Tokenize()
	// The parser filters toks in place, so value references are read first.
	var refs *nameRefs
	if Applies(path) && strings.Contains(res.Code, "import") {
		refs = referencedNames(toks)
	}
	p := parser.New(toks)
	p.Filename = path
	p.SetSource(res.Code)
	prog := p.ParseProgram()
	res.RemapProgram(prog)
	errs := res.RemapErrors(p.Errors())
	if refs != nil && len(errs) == 0 {
		elideTypeOnlyImports(prog, path, src, refs)
	}
	return prog, errs
}

// definesEnv reports whether src reads an environment root that opts.Define
// replaces.
func definesEnv(src string, opts Options) bool {
	if len(opts.Define) == 0 {
		return false
	}
	return strings.Contains(src, "process.env") || strings.Contains(src, "import.meta.env")
}

// parseStripped parses a JavaScript source after esbuild applied Define. ok is
// false when esbuild or the parser rejects the output, and the caller parses
// the source as written instead.
func parseStripped(path, src string, opts Options) (*ast.Program, []error, bool) {
	res, err := Strip(path, src, opts)
	if err != nil {
		return nil, nil, false
	}
	p := parser.New(lexer.ForFile(path, res.Code).Tokenize())
	p.Filename = path
	p.SetSource(res.Code)
	prog := p.ParseProgram()
	if len(p.Errors()) > 0 {
		return nil, nil, false
	}
	res.RemapProgram(prog)
	return prog, nil, true
}

func usesDecorators(errs []error) bool {
	for _, err := range errs {
		if strings.Contains(err.Error(), parser.DecoratorsUnsupported) {
			return true
		}
	}
	return false
}
