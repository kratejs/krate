package build

import (
	"encoding/json"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// nodeESMDirectorySpec rewrites an external package subpath import that Node
// ESM would resolve to a directory (ERR_UNSUPPORTED_DIR_IMPORT) into the file
// esbuild resolved, as a subpath of the same package. A package such as pliny
// exports "./*": "./*", so `pliny/newsletter` maps to the newsletter/
// directory; esbuild and webpack load its index file, Node does not. The new
// subpath must be one the package's exports allow, and a subpath the exports
// name exactly is left alone, since Node uses that target as it is.
func nodeESMDirectorySpec(spec, resolved string) (string, bool) {
	name := packageName(spec)
	sub := strings.TrimPrefix(strings.TrimPrefix(spec, name), "/")
	if name == "" || sub == "" || strings.HasPrefix(sub, ".") {
		return "", false
	}
	root := packageRootOf(resolved)
	if root == "" {
		return "", false
	}
	rel, err := filepath.Rel(root, resolved)
	if err != nil {
		return "", false
	}
	rel = "./" + filepath.ToSlash(rel)
	isDir := func(target string) bool {
		fi, err := os.Stat(filepath.Join(root, filepath.FromSlash(target)))
		return err == nil && fi.IsDir()
	}
	data, err := os.ReadFile(filepath.Join(root, "package.json"))
	if err != nil {
		return "", false
	}
	var pkg struct {
		Exports json.RawMessage `json:"exports"`
	}
	if json.Unmarshal(data, &pkg) != nil {
		return "", false
	}
	if len(pkg.Exports) == 0 || string(pkg.Exports) == "null" {
		// Without exports Node ESM still loads neither a directory nor an
		// extensionless file, so the resolved file is imported by its path.
		if isDir(sub) && strings.HasPrefix(rel, "./"+sub+"/") {
			return name + "/" + strings.TrimPrefix(rel, "./"), true
		}
		return "", false
	}
	var keys map[string]json.RawMessage
	if json.Unmarshal(pkg.Exports, &keys) != nil {
		return "", false
	}
	if _, exact := keys["./"+sub]; exact {
		return "", false
	}
	// Node prefers the pattern with the longest prefix.
	names := make([]string, 0, len(keys))
	for k := range keys {
		names = append(names, k)
	}
	sort.Slice(names, func(i, j int) bool {
		if len(names[i]) != len(names[j]) {
			return len(names[i]) > len(names[j])
		}
		return names[i] < names[j]
	})
	for _, k := range names {
		raw := keys[k]
		kBefore, kAfter, ok := strings.Cut(k, "*")
		target := exportTargetString(raw)
		tBefore, tAfter, tok := strings.Cut(target, "*")
		if !ok || !tok {
			continue
		}
		// The original subpath must match this pattern and land on a
		// directory that holds the resolved file.
		want := "./" + sub
		if !strings.HasPrefix(want, kBefore) || !strings.HasSuffix(want, kAfter) || len(want) < len(kBefore)+len(kAfter) {
			continue
		}
		dir := tBefore + want[len(kBefore):len(want)-len(kAfter)] + tAfter
		if !isDir(dir) || !strings.HasPrefix(rel, strings.TrimSuffix(dir, "/")+"/") {
			continue
		}
		if !strings.HasPrefix(rel, tBefore) || !strings.HasSuffix(rel, tAfter) || len(rel) < len(tBefore)+len(tAfter) {
			continue
		}
		star := rel[len(tBefore) : len(rel)-len(tAfter)]
		return name + "/" + strings.TrimPrefix(kBefore+star+kAfter, "./"), true
	}
	return "", false
}

// exportTargetString is the target of a package.json exports entry Node would
// use for an import: a string, or the "node", "import" or "default" branch of
// a conditions object.
func exportTargetString(raw json.RawMessage) string {
	var s string
	if json.Unmarshal(raw, &s) == nil {
		return s
	}
	var conds map[string]json.RawMessage
	if json.Unmarshal(raw, &conds) != nil {
		return ""
	}
	for _, c := range []string{"node", "import", "default"} {
		if v, ok := conds[c]; ok {
			if t := exportTargetString(v); t != "" {
				return t
			}
		}
	}
	return ""
}
