package migrate

import (
	"regexp"
	"strings"
)

// nextGlobalImport matches an import of next/link, next/image or next/head
// with a default binding, named bindings or both.
var nextGlobalImport = regexp.MustCompile(`(?m)^[ \t]*import[ \t]+(type[ \t]+)?(?:([A-Za-z_$][\w$]*)[ \t]*,?[ \t]*)?(?:\{([^}]*)\})?[ \t]*from[ \t]+(["'])next/(link|image|head)["'][ \t]*;?[ \t]*\r?\n?`)

// nextGlobalTag is the Krate built-in each module's default export becomes.
var nextGlobalTag = map[string]string{"link": "Link", "image": "Image", "head": "Head"}

// nextGlobalTypes maps the type exports of next/link and next/image to the
// @krate/runtime types of the built-ins.
var nextGlobalTypes = map[string]map[string]string{
	"link":  {"LinkProps": "LinkProps"},
	"image": {"ImageProps": "ImageProps"},
}

var nextGlobalUnsupported = map[string]string{
	"StaticImageData":  "StaticImageData has no Krate type: an imported image is its URL string, so type it as string",
	"getImageProps":    "getImageProps has no Krate equivalent; render <Image> (or <picture> by hand)",
	"ImageLoader":      "custom image loaders are not supported; Krate's <Image> optimises images during the build",
	"ImageLoaderProps": "custom image loaders are not supported; Krate's <Image> optimises images during the build",
}

// rewriteNextGlobalImports drops or repoints imports of next/link, next/image
// and next/head. A default import named like the built-in (import Image from
// "next/image") is dropped: the tag is a Krate global. Another name becomes an
// alias of the runtime export, the prop types move to @krate/runtime as
// import type, and names with no equivalent stay on the Next module and are
// reported.
func rewriteNextGlobalImports(src string) (string, []string, []string) {
	var rewrites, manual []string
	var imageTags []string
	out := nextGlobalImport.ReplaceAllStringFunc(src, func(stmt string) string {
		m := nextGlobalImport.FindStringSubmatch(stmt)
		typeOnly, def, named, quote, mod := m[1] != "", m[2], m[3], m[4], m[5]
		if def == "" && strings.TrimSpace(named) == "" {
			return stmt
		}
		indent := stmt[:len(stmt)-len(strings.TrimLeft(stmt, " \t"))]
		eol := ""
		if strings.HasSuffix(stmt, "\n") {
			eol = "\n"
		}
		global := nextGlobalTag[mod]
		var values, types, rest []string
		addTag := func(local string) {
			if mod == "image" {
				imageTags = append(imageTags, local)
			}
		}
		if def != "" && !typeOnly {
			addTag(def)
			if def != global {
				values = append(values, global+" as "+def)
			}
		}
		for _, spec := range strings.Split(named, ",") {
			spec = strings.TrimSpace(spec)
			if spec == "" {
				continue
			}
			isType := typeOnly || strings.HasPrefix(spec, "type ")
			name := strings.TrimSpace(strings.TrimPrefix(spec, "type "))
			local := name
			if a, b, ok := strings.Cut(name, " as "); ok {
				name, local = strings.TrimSpace(a), strings.TrimSpace(b)
			}
			if to, ok := nextGlobalTypes[mod][name]; ok {
				if to == local {
					types = append(types, to)
				} else {
					types = append(types, to+" as "+local)
				}
				continue
			}
			if name == "default" && !isType {
				addTag(local)
				if local != global {
					values = append(values, global+" as "+local)
				}
				continue
			}
			rest = append(rest, spec)
			reason := name + " from next/" + mod + " has no Krate equivalent and was left on next/" + mod
			if msg, ok := nextGlobalUnsupported[name]; ok {
				reason = msg + " (it was left on next/" + mod + ")"
			}
			manual = append(manual, reason)
		}
		var lines []string
		if len(values) > 0 {
			lines = append(lines, indent+"import { "+strings.Join(values, ", ")+" } from "+quote+"@krate/runtime"+quote+";")
		}
		if len(types) > 0 {
			lines = append(lines, indent+"import type { "+strings.Join(types, ", ")+" } from "+quote+"@krate/runtime"+quote+";")
		}
		if len(rest) > 0 {
			kw := "import "
			if typeOnly {
				kw = "import type "
			}
			lines = append(lines, indent+kw+"{ "+strings.Join(rest, ", ")+" } from "+quote+"next/"+mod+quote+";")
		}
		if len(lines) == 0 {
			return ""
		}
		return strings.Join(lines, "\n") + eol
	})
	if out != src {
		rewrites = append(rewrites, "rewrote next/link, next/image and next/head imports to the Krate built-ins (<Link>, <Image>, <Head>)")
	}
	for _, tag := range imageTags {
		if dynamicImageSrc(out, tag) {
			manual = append(manual, "<"+tag+"> gets a src that is not a literal string: Krate optimises <Image> during the build, so in a prerendered page a src only known at run time fails with KR8803, and in a page rendered per request (async page, fetched data) it renders a plain <img> without resizing, srcset or blur placeholder (className and other props are kept); check these images and use a plain <img> where that is what you want")
		}
	}
	return out, rewrites, manual
}

// dynamicImageSrc reports whether a <tag> element passes src an expression
// other than a string, a template without substitutions, or a module-level
// const or import (which the build can resolve).
func dynamicImageSrc(src, tag string) bool {
	re := regexp.MustCompile(`<` + regexp.QuoteMeta(tag) + `\b[^>]*?\bsrc=\{\s*([^}]*?)\s*\}`)
	for _, m := range re.FindAllStringSubmatch(src, -1) {
		v := m[1]
		switch {
		case len(v) >= 2 && (v[0] == '"' || v[0] == '\'') && v[len(v)-1] == v[0]:
			continue
		case len(v) >= 2 && v[0] == '`' && v[len(v)-1] == '`' && !strings.Contains(v, "${"):
			continue
		case isIdent(v) && moduleConstOrImport(src, v):
			continue
		case propPassthrough(src, v):
			// A wrapper passing its own src prop on: the build resolves it per
			// call site, and reports a call site whose value is dynamic.
			continue
		}
		return true
	}
	return false
}

func isIdent(s string) bool {
	if s == "" {
		return false
	}
	for i, r := range s {
		if r == '_' || r == '$' || (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (i > 0 && r >= '0' && r <= '9') {
			continue
		}
		return false
	}
	return true
}

// propPassthrough reports whether v reads a component's own prop: a name
// destructured in a parameter list (`({ src, ...rest }) =>`) or `p.name` of a
// parameter p.
func propPassthrough(src, v string) bool {
	if isIdent(v) {
		return regexp.MustCompile(`\(\s*\{[^()]*\b` + regexp.QuoteMeta(v) + `\b[^()]*\}`).MatchString(src)
	}
	obj, prop, ok := strings.Cut(v, ".")
	if !ok || !isIdent(obj) || !isIdent(prop) {
		return false
	}
	return regexp.MustCompile(`(?:function\s*\w*\s*\(|\(|\b)\s*` + regexp.QuoteMeta(obj) + `\s*(?::[^)]*)?\)\s*(?:=>|\{)`).MatchString(src)
}

func moduleConstOrImport(src, name string) bool {
	q := regexp.QuoteMeta(name)
	return regexp.MustCompile(`(?m)^(?:export\s+)?const\s+`+q+`\s*=\s*["'`+"`"+`]`).MatchString(src) ||
		regexp.MustCompile(`(?m)^\s*import\s+`+q+`\s+from\s`).MatchString(src)
}
