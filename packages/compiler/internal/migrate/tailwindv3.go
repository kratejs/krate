package migrate

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

var tailwindPluginRef = regexp.MustCompile(`['"]((?:@tailwindcss/|tailwindcss-)[A-Za-z0-9._-]+)['"]`)

// tailwindMajor returns the major version of a version or range string such as
// "3.4.17", "^3.3.0" or "~3": -1 when it names no single major (a tag, a URL,
// "^3 || ^4").
func tailwindMajor(v string) int {
	v = strings.TrimSpace(v)
	if v == "" || strings.Contains(v, "||") {
		return -1
	}
	v = strings.TrimLeft(v, "^~=<>v ")
	n, i := 0, 0
	for i < len(v) && v[i] >= '0' && v[i] <= '9' {
		n = n*10 + int(v[i]-'0')
		i++
	}
	if i == 0 {
		return -1
	}
	return n
}

// tailwindVersion returns the version of tailwindcss the project uses: the
// installed one when node_modules has it, else the declared range.
func tailwindVersion(abs string) string {
	declared := ""
	if data, err := os.ReadFile(filepath.Join(abs, "package.json")); err == nil {
		var pkg struct {
			Dependencies    map[string]string `json:"dependencies"`
			DevDependencies map[string]string `json:"devDependencies"`
		}
		if json.Unmarshal(data, &pkg) == nil {
			if declared = pkg.Dependencies["tailwindcss"]; declared == "" {
				declared = pkg.DevDependencies["tailwindcss"]
			}
		}
	}
	if declared == "" {
		return ""
	}
	if data, err := os.ReadFile(filepath.Join(abs, "node_modules", "tailwindcss", "package.json")); err == nil {
		var inst struct {
			Version string `json:"version"`
		}
		if json.Unmarshal(data, &inst) == nil && inst.Version != "" {
			return inst.Version
		}
	}
	return declared
}

// flagTailwindV3 adds a manual item for a project on Tailwind v3. Krate
// generates Tailwind v4 output, so the same classes look different, and JS
// plugins are not run; nothing in the build stops, so without this the
// differences only show up as a page that looks slightly off.
func flagTailwindV3(abs string, rep *Report) {
	version := tailwindVersion(abs)
	if tailwindMajor(version) != 3 {
		return
	}
	source := "package.json"
	var plugins []string
	for _, name := range []string{"tailwind.config.ts", "tailwind.config.js", "tailwind.config.mjs", "tailwind.config.cjs"} {
		data, err := os.ReadFile(filepath.Join(abs, name))
		if err != nil {
			continue
		}
		source = name
		seen := map[string]bool{}
		for _, m := range tailwindPluginRef.FindAllStringSubmatch(string(data), -1) {
			// Built into Tailwind v3.3+ and v4: nothing is lost.
			if m[1] == "@tailwindcss/line-clamp" || m[1] == "@tailwindcss/container-queries" || seen[m[1]] {
				continue
			}
			seen[m[1]] = true
			plugins = append(plugins, m[1])
		}
		break
	}
	sort.Strings(plugins)
	reason := "Tailwind v3 project (tailwindcss " + version + "): Krate generates Tailwind v4 output, so the same classes look different. " +
		"The default border colour is currentcolor (v3: gray-200), so a bare `border` is now as dark as the text; " +
		"`shadow-sm` is the old `shadow-xs` (and `shadow` is the old `shadow-sm`), `rounded-sm`, `blur-sm` and `ring` changed the same way (`ring` is 1px currentcolor, not 3px blue), " +
		"and `outline-none` is `outline-hidden`; `outline-2` and the other outline widths now also set `outline-style: solid`; " +
		"the default palette is in oklch and some shades differ slightly from the v3 hex values"
	hint := "keep the old border colour with `@layer base { *, ::after, ::before, ::backdrop, ::file-selector-button { border-color: var(--color-gray-200, currentcolor); } }` in the global CSS; " +
		"rename the classes as listed in Upgrading > Tailwind output follows v4; pin any shade that must stay exact in theme.extend.colors"
	if len(plugins) > 0 {
		reason += "; the JS plugins " + strings.Join(plugins, ", ") + " in the config are not run, so the classes and base styles they add (form field resets, prose, ...) are missing"
		hint += "; write the styles those plugins provided by hand"
	} else {
		reason += "; JS plugins in the config, if you add any, are not run"
	}
	rep.Manual = append(rep.Manual, ManualItem{Source: source, Reason: reason, Hint: hint, Severity: SeverityAdvisory})
}
