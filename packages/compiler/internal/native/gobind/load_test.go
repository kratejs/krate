package gobind

import (
	"errors"
	"go/build"
	"go/token"
	"go/types"
	"path/filepath"
	"testing"
)

func TestListedSourceImporterIgnoresBakedGOROOT(t *testing.T) {
	root := newApp(t, "app")
	dir := filepath.Join(root, "src", "lib")
	listed, byDir, goErr, err := goList(root, []string{"./src/lib"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if goErr != "" {
		t.Fatalf("go list error: %s", goErr)
	}
	lp := listed[byDir[filepath.Clean(dir)]]
	if lp == nil {
		t.Fatalf("missing listed package for %s", dir)
	}

	// Simulate a prebuilt binary whose compiled-in runtime.GOROOT() points at
	// a CI runner path that does not exist on the user's machine.
	origGOROOT := build.Default.GOROOT
	build.Default.GOROOT = filepath.Join(t.TempDir(), "nonexistent-ci-goroot")
	t.Cleanup(func() { build.Default.GOROOT = origGOROOT })

	fset := token.NewFileSet()
	exp := newExportImporter(fset, listed)
	exp.useSource(fset)

	up, errs, ok := safeCheckPackage(fset, exp.forPackage(lp), lp)
	if !ok {
		t.Fatal("safeCheckPackage returned ok=false under listedSourceImporter")
	}
	if len(errs) > 0 {
		t.Fatalf("unexpected load errors: %+v", errs)
	}
	for _, name := range []string{"List", "Watch", "Count"} {
		if up.pkg.Scope().Lookup(name) == nil {
			t.Errorf("expected exported symbol %q in checked package", name)
		}
	}
}

type failingImporter struct {
	panicVal any
	err      error
}

func (f failingImporter) Import(path string) (*types.Package, error) {
	if f.panicVal != nil {
		panic(f.panicVal)
	}
	return nil, f.err
}

func TestSafeCheckPackageDetectsExportDataFailures(t *testing.T) {
	root := newApp(t, "app")
	dir := filepath.Join(root, "src", "lib")
	listed, byDir, goErr, err := goList(root, []string{"./src/lib"}, nil)
	if err != nil || goErr != "" {
		t.Fatalf("goList: %v %s", err, goErr)
	}
	lp := listed[byDir[filepath.Clean(dir)]]
	if lp == nil {
		t.Fatalf("missing listed package for %s", dir)
	}

	cases := []struct {
		name string
		imp  types.Importer
	}{
		{"panic", failingImporter{panicVal: "cannot decode export data: version 99"}},
		{"error_export_data", failingImporter{err: errors.New("cannot read export data")}},
		{"error_unsupported_version", failingImporter{err: errors.New("unsupported version: 99")}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fset := token.NewFileSet()
			_, _, ok := safeCheckPackage(fset, tc.imp, lp)
			if ok {
				t.Fatalf("expected ok=false for %s", tc.name)
			}
		})
	}
}
