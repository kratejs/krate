package migrate

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

var tailwindPluginDirective = regexp.MustCompile(`(?m)^[ \t]*@plugin[ \t]+["']([^"']+)["']`)

// flagTailwindPlugins reports Tailwind CSS-first `@plugin "..."` directives:
// Krate removes them at build time because it does not run JS plugins, so
// the classes they generate (prose, form-input, ...) are silently missing.
func flagTailwindPlugins(abs string, rep *Report) {
	found := map[string][]string{}
	_ = filepath.WalkDir(abs, func(p string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		rel, _ := filepath.Rel(abs, p)
		rel = filepath.ToSlash(rel)
		if d.IsDir() {
			if rel != "." && skipDir(d.Name()) {
				return filepath.SkipDir
			}
			return nil
		}
		if strings.ToLower(filepath.Ext(rel)) != ".css" {
			return nil
		}
		data, err := os.ReadFile(p)
		if err != nil || !strings.Contains(string(data), "@plugin") {
			return nil
		}
		for _, m := range tailwindPluginDirective.FindAllStringSubmatch(string(data), -1) {
			found[rel] = append(found[rel], m[1])
		}
		return nil
	})
	files := make([]string, 0, len(found))
	for f := range found {
		files = append(files, f)
	}
	sort.Strings(files)
	for _, f := range files {
		rep.Manual = append(rep.Manual, ManualItem{
			Source:   f,
			Reason:   "Tailwind @plugin " + strings.Join(found[f], ", ") + " is not supported: Krate does not run Tailwind JS plugins, removes the directive at build time, and the classes the plugin generates will be missing",
			Hint:     "write the equivalent CSS by hand (for @tailwindcss/typography, styles for the prose classes), see Styling in the docs",
			Severity: SeverityAdvisory,
		})
	}
}

var contentlayerPackages = []string{"contentlayer2", "contentlayer", "next-contentlayer2", "next-contentlayer"}

// flagContentlayer reports a contentlayer setup. contentlayer generates the
// `contentlayer/generated` module from its own CLI, which `next build`
// triggered through withContentlayer in next.config; Krate never runs it, so
// the build fails on the missing module until the CLI runs first.
func flagContentlayer(abs string, rep *Report) {
	data, err := os.ReadFile(filepath.Join(abs, "package.json"))
	if err != nil {
		return
	}
	var pkg struct {
		Dependencies    map[string]string `json:"dependencies"`
		DevDependencies map[string]string `json:"devDependencies"`
	}
	if json.Unmarshal(data, &pkg) != nil {
		return
	}
	cli := ""
	for _, name := range contentlayerPackages {
		_, a := pkg.Dependencies[name]
		_, b := pkg.DevDependencies[name]
		if a || b {
			cli = strings.TrimPrefix(name, "next-")
			break
		}
	}
	if cli == "" {
		return
	}
	rep.Manual = append(rep.Manual, ManualItem{
		Source: "package.json",
		Reason: "contentlayer generates the contentlayer/generated module with its own CLI, which withContentlayer ran during next build; krate build does not run it, so imports of contentlayer/generated fail",
		Hint:   "run `" + cli + " build` before `krate build` (for example `\"build\": \"" + cli + " build && krate build\"`, and run `" + cli + " dev` next to `krate dev`)",
	})
}
