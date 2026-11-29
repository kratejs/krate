package migrate

import (
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strings"
)

// The Auth.js v5 split config (Next Learn): auth.config.ts exports the shared
// options, auth.ts calls NextAuth({ ...authConfig, providers }) and the
// middleware calls NextAuth(authConfig). Every instance must agree on the cookie
// names, so cookies.prefix "authjs" goes into the shared object.

var jsIdent = regexp.MustCompile(`^[A-Za-z_$][\w$]*$`)

// authConfigRef is a NextAuth(name) call whose config is imported from spec.
type authConfigRef struct {
	from, spec, name string // name is the exported name, or "default"
}

// localObjectDecl returns the index of the `{` of `const name = {` (with an
// optional type annotation) in src, or -1.
func localObjectDecl(src, name string) int {
	re := regexp.MustCompile(`(?m)(?:^|[;\s])(?:export\s+)?(?:const|let|var)\s+` + regexp.QuoteMeta(name) + `\s*(?::[^=;]*)?=\s*`)
	for _, m := range re.FindAllStringIndex(src, -1) {
		if m[1] < len(src) && src[m[1]] == '{' {
			return m[1]
		}
	}
	return -1
}

var importDecl = regexp.MustCompile(`\bimport\s+(type\s+)?([^;'"]*?)\s*from\s*["']([^"']+)["']`)

// importedBinding reports the module and exported name a local value import
// comes from.
func importedBinding(src, local string) (spec, name string, ok bool) {
	for _, m := range importDecl.FindAllStringSubmatch(src, -1) {
		if m[1] != "" {
			continue
		}
		def, named, _ := parseImportClause(m[2])
		if def == local {
			return m[3], "default", true
		}
		for _, n := range named {
			if n.local == local && !n.typ {
				return m[3], n.imported, true
			}
		}
	}
	return "", "", false
}

// authModuleCandidates lists the project files an import specifier may name:
// relative specifiers and the @/ alias (src/ or the project root).
func authModuleCandidates(from, spec string) []string {
	var bases []string
	switch {
	case strings.HasPrefix(spec, "./") || strings.HasPrefix(spec, "../"):
		bases = []string{path.Join(path.Dir(filepath.ToSlash(from)), spec)}
	case strings.HasPrefix(spec, "@/"):
		bases = []string{path.Join("src", spec[2:]), spec[2:]}
	default:
		return nil
	}
	var out []string
	for _, b := range bases {
		for _, ext := range []string{"", ".ts", ".tsx", ".js", ".mjs", ".jsx", "/index.ts", "/index.js"} {
			out = append(out, b+ext)
		}
	}
	return out
}

// exportedObject returns the `{` of the object literal exported as name
// (`export const name = {`, `export default {`, or `export default local` of a
// local object), or -1.
func exportedObject(src, name string) int {
	if name != "default" {
		re := regexp.MustCompile(`(?m)(?:^|[;\s])export\s+(?:const|let|var)\s+` + regexp.QuoteMeta(name) + `\s*(?::[^=;]*)?=\s*`)
		if m := re.FindStringIndex(src); m != nil && m[1] < len(src) && src[m[1]] == '{' {
			return m[1]
		}
		// const name = {...}; export { name }
		if regexp.MustCompile(`export\s*\{[^}]*\b` + regexp.QuoteMeta(name) + `\b[^}]*\}`).MatchString(src) {
			return localObjectDecl(src, name)
		}
		return -1
	}
	m := regexp.MustCompile(`(?m)(?:^|[;\s])export\s+default\s+`).FindStringIndex(src)
	if m == nil {
		return -1
	}
	rest := src[m[1]:]
	if strings.HasPrefix(rest, "{") {
		return m[1]
	}
	if id := regexp.MustCompile(`^[A-Za-z_$][\w$]*`).FindString(rest); id != "" {
		return localObjectDecl(src, id)
	}
	return -1
}

// resolveAuthConfigRefs adds cookies.prefix "authjs" to the shared config
// objects NextAuth(config) calls import, planning the config file when it was
// not planned yet. A config it cannot find or edit is a manual item.
func resolveAuthConfigRefs(rep *Report, root string, refs []authConfigRef) {
	for _, ref := range refs {
		var target *PlannedFile
		var rel string
		var data []byte
		for _, cand := range authModuleCandidates(ref.from, ref.spec) {
			for i := range rep.Files {
				f := &rep.Files[i]
				if len(f.Content) > 0 && (filepath.ToSlash(f.Source) == cand || (f.Source == "" && filepath.ToSlash(f.Target) == cand)) {
					target, rel = f, cand
					break
				}
			}
			if target != nil {
				break
			}
			if b, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(cand))); err == nil {
				rel, data = cand, b
				break
			}
		}
		fail := func(why string) {
			rep.Manual = append(rep.Manual, ManualItem{
				Source: ref.from,
				Reason: "NextAuth(" + ref.name + ") reads its config from " + ref.spec + ", " + why + ", so cookies.prefix was not added",
				Hint:   "add `cookies: { prefix: \"authjs\" }` to that shared config object so every defineAuth instance (auth.ts and the middleware) uses the Auth.js cookie names; instances that disagree never see each other's sessions (" + authDocs + ")",
			})
		}
		if rel == "" {
			fail("which the migrator could not find")
			continue
		}
		src := string(data)
		if target != nil {
			src = string(target.Content)
		}
		open := exportedObject(src, ref.name)
		if open < 0 {
			fail("where `" + ref.name + "` is not an exported object literal")
			continue
		}
		closeIdx, ok := matchBracket(src, open)
		if !ok {
			fail("which could not be parsed")
			continue
		}
		quote := "'"
		if strings.Contains(src, `from "`) && !strings.Contains(src, `from '`) {
			quote = `"`
		}
		insert, at, reason, hint := authCookiePrefixEdit(src, open, closeIdx, quote)
		if reason != "" {
			rep.Manual = append(rep.Manual, ManualItem{Source: rel, Reason: reason, Hint: hint})
			continue
		}
		if at < 0 {
			continue
		}
		out := src[:at] + insert + src[at:]
		note := "added cookies.prefix \"authjs\" to the shared NextAuth config, so every defineAuth instance that uses it keeps the Auth.js cookie names"
		if target != nil {
			target.Content = []byte(out)
			target.Rewrites = append(target.Rewrites, note)
			continue
		}
		rep.Files = append(rep.Files, PlannedFile{Kind: KindModule, Source: rel, Target: rel, Content: []byte(out), orig: data, Rewrites: []string{note}})
	}
}
