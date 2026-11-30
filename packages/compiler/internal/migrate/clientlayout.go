package migrate

import (
	"regexp"
	"strings"
)

// packageImportSpec matches the bare specifier of an import with bindings.
var packageImportSpec = regexp.MustCompile(`(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?[^'"\n;]*?\bfrom[ \t]*["']([^"'./][^"']*)["']`)

// clientLayoutUsesPackages reports whether a "use client" layout imports a
// component package (anything but React and Krate), whose components become
// islands that cannot read the layout's state.
func clientLayoutUsesPackages(src string) bool {
	for _, m := range packageImportSpec.FindAllStringSubmatch(src, -1) {
		if strings.HasPrefix(strings.TrimSpace(m[0]), "import type") {
			continue
		}
		spec := m[1]
		switch {
		case spec == "react", spec == "react-dom", strings.HasPrefix(spec, "react/"), strings.HasPrefix(spec, "react-dom/"),
			strings.HasPrefix(spec, "@krate/"), strings.HasPrefix(spec, "next/"), strings.HasPrefix(spec, "@/"), strings.HasPrefix(spec, "~/"):
			continue
		}
		return true
	}
	return false
}

// planLayout plans a layout. A "use client" layout that uses component
// packages is split as Next.js runs it: the original moves to src/migrated as
// a client component, and the layout becomes an async server layout that
// renders it around the page, so its state reaches the package components
// (an island inside a synchronous layout cannot read layout state, KR8013).
func planLayout(root, source, target, ext, prefix string, rep *Report) {
	f := planned(root, source, target, KindLayout, ext, rep)
	src := string(f.Content)
	if !hasUseClientDirective(src) || !clientLayoutUsesPackages(src) || !regexp.MustCompile(`\bexport\s+default\b`).MatchString(src) {
		rep.Files = append(rep.Files, f)
		return
	}
	shell := "src/migrated/" + strings.TrimPrefix(prefix, "src/") + strings.TrimPrefix(source, prefix)
	f.Kind, f.Target = KindAsset, shell
	f.Rewrites = append(f.Rewrites, "\"use client\" layout: copied as a client component; "+target+" renders it around the page")
	rep.Files = append(rep.Files, f)
	mod := relativeModulePath(target, shell)
	mod = strings.TrimSuffix(mod, ext)
	body := "import ClientLayout from \"" + mod + "\";\n\n" +
		"// The original \"use client\" layout renders as a client component, as in Next.js.\n" +
		"export default async function Layout({ children }: { children?: any }) {\n  return <ClientLayout>{children}</ClientLayout>;\n}\n"
	if ext == ".jsx" || ext == ".js" {
		body = strings.Replace(body, "{ children }: { children?: any }", "{ children }", 1)
	}
	rep.Files = append(rep.Files, PlannedFile{Kind: KindLayout, Target: target, Content: []byte(body), Rewrites: []string{"generated an async layout around the \"use client\" layout " + shell}, Dependencies: []string{shell}})
	rep.Info = append(rep.Info, source+" is a \"use client\" layout that uses component packages: it was copied to "+shell+" and "+target+" is an async layout that renders it, so pages below it render per request")
}
