package gobind

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"go/ast"
	"go/importer"
	"go/parser"
	"go/scanner"
	"go/token"
	"go/types"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"

	"github.com/kratejs/krate/packages/compiler/internal/native/goenv"
	"github.com/kratejs/krate/packages/compiler/internal/native/gostep"
)

// listedPkg is the part of `go list -json` output that gobind reads.
type listedPkg struct {
	ImportPath      string
	Dir             string
	Name            string
	Export          string
	GoFiles         []string
	CompiledGoFiles []string
	CgoFiles        []string
	ImportMap       map[string]string
	// Match lists the command-line patterns that named the package; it maps
	// a listed directory to its package without comparing path spellings,
	// which differ on Windows (drive letter case, short names).
	Match  []string
	Module *struct {
		Path string
		Dir  string
	}
	Error *struct {
		Err string
	}
}

// listSpec says how one package directory is listed: in which directory,
// with which package pattern (default "./<dir relative to the directory>") and
// environment (default the process's).
type listSpec struct {
	root    string
	pattern string
	env     []string
}

// goListIn runs goList once per listing directory and merges the results.
func goListIn(specs map[string]listSpec, dirs []string) (map[string]*listedPkg, map[string]string, string, error) {
	type group struct {
		env  []string
		pats []string
	}
	groups := map[string]*group{}
	patOf := map[string][2]string{}
	var order []string
	for _, d := range dirs {
		sp := specs[filepath.Clean(d)]
		pat := sp.pattern
		if pat == "" {
			rel, err := filepath.Rel(sp.root, d)
			if err != nil {
				return nil, nil, "", err
			}
			pat = "./" + filepath.ToSlash(rel)
		}
		g, ok := groups[sp.root]
		if !ok {
			g = &group{env: sp.env}
			groups[sp.root] = g
			order = append(order, sp.root)
		}
		g.pats = append(g.pats, pat)
		patOf[filepath.Clean(d)] = [2]string{sp.root, pat}
	}
	pkgs := map[string]*listedPkg{}
	byDir := map[string]string{}
	byPat := map[[2]string]string{}
	var msgs []string
	for _, r := range order {
		p, bd, msg, err := goList(r, groups[r].pats, groups[r].env)
		if err != nil {
			return nil, nil, "", err
		}
		for k, v := range p {
			pkgs[k] = v
			for _, m := range v.Match {
				byPat[[2]string{r, m}] = k
			}
		}
		for k, v := range bd {
			byDir[k] = v
		}
		if msg != "" {
			msgs = append(msgs, msg)
		}
	}
	for d, rp := range patOf {
		if ip, ok := byPat[rp]; ok {
			byDir[d] = ip
		}
	}
	return pkgs, byDir, strings.Join(msgs, "\n"), nil
}

// goList runs `go list -export -deps` in root for the package directories and
// returns every listed package by import path, plus the import path each
// directory resolved to.
func goList(root string, pats []string, env []string) (map[string]*listedPkg, map[string]string, string, error) {
	goBin, err := exec.LookPath("go")
	if err != nil {
		return nil, nil, "", errors.New("the go command was not found on PATH; Go host code needs the Go toolchain")
	}
	args := []string{"list", "-e", "-export", "-compiled", "-deps",
		"-json=ImportPath,Dir,Name,Export,GoFiles,CompiledGoFiles,CgoFiles,ImportMap,Match,Module,Error"}
	args = append(args, pats...)
	cmd := exec.Command(goBin, args...)
	cmd.Dir = root
	if env == nil {
		env = goenv.Env(root)
	} else {
		env = goenv.WithPWD(env, root)
	}
	cmd.Env = env
	// -export compiles every dependency, which is the slow part of a first
	// build; the step shows progress only if it runs for a while.
	outB, errB, runErr := gostep.Run(gostep.Step{
		Label: "Compiling Go dependencies", Note: "first build can take a few minutes",
		Doing: "compiling Go dependencies", Lazy: true,
	}, cmd)
	stdout, stderr := bytes.NewBuffer(outB), bytes.NewBuffer(errB)

	pkgs := map[string]*listedPkg{}
	byDir := map[string]string{}
	dec := json.NewDecoder(stdout)
	for {
		var p listedPkg
		if err := dec.Decode(&p); err != nil {
			if err != io.EOF && runErr == nil {
				return nil, nil, "", fmt.Errorf("reading go list output: %w", err)
			}
			break
		}
		pkgs[p.ImportPath] = &p
		byDir[filepath.Clean(p.Dir)] = p.ImportPath
	}
	msg := ""
	if runErr != nil {
		msg = strings.TrimSpace(stderr.String())
		if msg == "" {
			msg = runErr.Error()
		}
	}
	return pkgs, byDir, msg, nil
}

// exportImporter reads compiler export data for every dependency go list
// reported, falling back to listedSourceImporter when the go toolchain writes
// export data newer than this binary's go/types can decode.
type exportImporter struct {
	pkgs   map[string]*listedPkg
	inner  types.Importer
	source bool
}

func newExportImporter(fset *token.FileSet, pkgs map[string]*listedPkg) *exportImporter {
	lookup := func(path string) (io.ReadCloser, error) {
		p := pkgs[path]
		if p == nil || p.Export == "" {
			return nil, fmt.Errorf("no export data for %q", path)
		}
		return os.Open(p.Export)
	}
	return &exportImporter{pkgs: pkgs, inner: importer.ForCompiler(fset, "gc", lookup)}
}

// forPackage returns an importer that applies the package's vendor mapping.
func (e *exportImporter) forPackage(p *listedPkg) types.Importer {
	return mappedImporter{e: e, m: p.ImportMap, dir: p.Dir}
}

// useSource switches to type-checking dependencies from the files go list
// already reported. Unlike importer.ForCompiler(fset, "source", nil), it never
// touches go/build.Default (whose baked-in GOROOT points at the CI runner that
// built krate), spawns no extra go list processes, and skips dependency
// function bodies.
func (e *exportImporter) useSource(fset *token.FileSet) {
	e.inner = newListedSourceImporter(fset, e.pkgs)
	e.source = true
}

// listedSourceImporter type-checks dependency packages directly from the
// CompiledGoFiles returned by go list, skipping function bodies.
type listedSourceImporter struct {
	fset    *token.FileSet
	pkgs    map[string]*listedPkg
	cache   map[string]*types.Package
	errs    map[string]error
	loading map[string]bool
	sizes   types.Sizes
}

func newListedSourceImporter(fset *token.FileSet, pkgs map[string]*listedPkg) *listedSourceImporter {
	return &listedSourceImporter{
		fset:    fset,
		pkgs:    pkgs,
		cache:   map[string]*types.Package{"unsafe": types.Unsafe},
		errs:    map[string]error{},
		loading: map[string]bool{},
		sizes:   types.SizesFor("gc", runtime.GOARCH),
	}
}

func (s *listedSourceImporter) Import(path string) (*types.Package, error) {
	if pkg, ok := s.cache[path]; ok {
		return pkg, nil
	}
	if err, ok := s.errs[path]; ok {
		return nil, err
	}
	if s.loading[path] {
		return nil, fmt.Errorf("import cycle involving %q", path)
	}
	lp := s.pkgs[path]
	if lp == nil {
		err := fmt.Errorf("package %q not in go list output", path)
		s.errs[path] = err
		return nil, err
	}
	s.loading[path] = true
	defer delete(s.loading, path)

	files := lp.CompiledGoFiles
	if len(files) == 0 {
		files = lp.GoFiles
	}
	asts := make([]*ast.File, 0, len(files))
	for _, f := range files {
		if !filepath.IsAbs(f) {
			f = filepath.Join(lp.Dir, f)
		}
		af, err := parser.ParseFile(s.fset, f, nil, parser.SkipObjectResolution)
		if af != nil {
			asts = append(asts, af)
		} else if err != nil {
			s.errs[path] = err
			return nil, err
		}
	}
	// Dependencies have already been compiled by `go list -export`, so any
	// type-check error here is from syntax newer than the Go that built krate
	// (e.g., Go 1.27 generic methods in stdlib). Record errors silently so
	// go/types still returns the populated package for all valid declarations.
	conf := types.Config{
		Importer:         listedMappedImporter{s: s, m: lp.ImportMap},
		IgnoreFuncBodies: true,
		Sizes:            s.sizes,
		Error:            func(error) {},
	}
	pkg, err := conf.Check(lp.ImportPath, s.fset, asts, nil)
	if pkg == nil {
		s.errs[path] = err
		return nil, err
	}
	s.cache[path] = pkg
	return pkg, nil
}

type listedMappedImporter struct {
	s *listedSourceImporter
	m map[string]string
}

func (m listedMappedImporter) Import(path string) (*types.Package, error) {
	if r, ok := m.m[path]; ok {
		path = r
	}
	return m.s.Import(path)
}

func isExportDataErr(msg string) bool {
	return strings.Contains(msg, "export data") || strings.Contains(msg, "unsupported version")
}

// safeCheckPackage is checkPackage that reports an unreadable export data
// panic or error as ok=false instead of crashing.
func safeCheckPackage(fset *token.FileSet, imp types.Importer, p *listedPkg) (up *userPkg, errs []loadErr, ok bool) {
	defer func() {
		if r := recover(); r != nil {
			if isExportDataErr(fmt.Sprint(r)) {
				up, errs, ok = nil, nil, false
				return
			}
			panic(r)
		}
	}()
	up, errs = checkPackage(fset, imp, p)
	for _, e := range errs {
		if isExportDataErr(e.msg) {
			return nil, nil, false
		}
	}
	return up, errs, true
}

type mappedImporter struct {
	e   *exportImporter
	m   map[string]string
	dir string
}

func (mi mappedImporter) Import(path string) (*types.Package, error) {
	if r, ok := mi.m[path]; ok {
		path = r
	}
	if mi.e.source {
		if from, ok := mi.e.inner.(types.ImporterFrom); ok {
			return from.ImportFrom(path, mi.dir, 0)
		}
	}
	return mi.e.inner.Import(path)
}

// userPkg is a Go package type-checked from source.
type userPkg struct {
	dir        string
	importPath string
	name       string
	modPath    string
	modDir     string
	files      []string // absolute paths of the non-test Go files
	pkg        *types.Package
	asts       []*ast.File
}

// loadErr is a positioned parse or type error.
type loadErr struct {
	pos token.Position
	msg string
}

// checkPackage parses and type-checks p from source.
func checkPackage(fset *token.FileSet, imp types.Importer, p *listedPkg) (*userPkg, []loadErr) {
	up := &userPkg{dir: p.Dir, importPath: p.ImportPath, name: p.Name}
	if p.Module != nil {
		up.modPath, up.modDir = p.Module.Path, p.Module.Dir
	}
	var errs []loadErr
	for _, f := range p.GoFiles {
		path := filepath.Join(p.Dir, f)
		up.files = append(up.files, path)
		af, err := parser.ParseFile(fset, path, nil, parser.ParseComments|parser.SkipObjectResolution)
		if list, ok := err.(scanner.ErrorList); ok {
			for _, e := range list {
				errs = append(errs, loadErr{pos: e.Pos, msg: e.Msg})
			}
			continue
		} else if err != nil {
			errs = append(errs, loadErr{pos: token.Position{Filename: path}, msg: err.Error()})
			continue
		}
		up.asts = append(up.asts, af)
	}
	if len(errs) > 0 {
		return up, errs
	}
	conf := types.Config{
		Importer: imp,
		Error: func(err error) {
			if te, ok := err.(types.Error); ok && !te.Soft {
				errs = append(errs, loadErr{pos: te.Fset.Position(te.Pos), msg: te.Msg})
			}
		},
	}
	pkg, _ := conf.Check(p.ImportPath, fset, up.asts, nil)
	up.pkg = pkg
	return up, errs
}
