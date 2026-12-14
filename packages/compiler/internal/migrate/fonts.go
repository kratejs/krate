package migrate

import (
	"fmt"
	"regexp"
	"sort"
	"strings"
)

const (
	nextFontHelper = "src/migrated/next-font.ts"
	nextFontCSS    = "src/migrated/next-fonts.css"
)

var (
	fontGoogleImport = regexp.MustCompile(`import\s+(?:type\s+)?\{([^}]*)\}\s+from\s+["']next/font/google["']`)
	fontLocalImport  = regexp.MustCompile(`import\s+([A-Za-z_$][\w$]*)\s+from\s+["']next/font/local["']\s*;?[ \t]*\r?\n?`)
)

// migrateNextFonts rewrites next/font imports. Google fonts go through a
// generated helper and the Google Fonts CSS endpoint. next/font/local calls and
// geist/font/{sans,mono} become generated @font-face CSS plus the font files
// copied into public/, with className/variable/style objects in place of the
// calls.
func migrateNextFonts(rep *Report, root string) {
	lf := newLocalFonts(root, rep)
	gf := newGoogleFonts(newFontMetricsSource(root))
	fonts := map[string]bool{}
	helperUse := map[string]string{} // export names still needing the runtime helper
	n := len(rep.Files)
	for i := 0; i < n; i++ {
		f := &rep.Files[i]
		if f.Kind == KindPublic || len(f.Content) == 0 {
			continue
		}
		src := string(f.Content)
		bindings := map[string]string{}
		for _, m := range fontGoogleImport.FindAllStringSubmatch(src, -1) {
			for _, item := range strings.Split(m[1], ",") {
				name, local := strings.TrimSpace(item), ""
				if i := strings.Index(name, " as "); i >= 0 {
					local = strings.TrimSpace(name[i+4:])
					name = strings.TrimSpace(name[:i])
				}
				if name != "" {
					fonts[name] = true
					if local == "" {
						local = name
					}
					bindings[local] = name
				}
			}
		}
		if len(bindings) > 0 && f.Source != "" {
			out, left := gf.rewriteCalls(rep, f.Source, src, bindings)
			for _, exp := range left {
				helperUse[exp] = exp
			}
			if out != src {
				src = out
				f.Content = []byte(out)
				f.Rewrites = append(f.Rewrites, "migrated next/font/google calls to generated CSS")
			}
		} else {
			for _, exp := range bindings {
				helperUse[exp] = exp
			}
		}
		if out, changed := lf.rewrite(f, src); changed {
			out = insertImportAfterDirective(out, "import \""+relativeModulePath(f.Target, nextFontCSS)+"\";\n")
			f.Content = []byte(out)
			f.Dependencies = append(f.Dependencies, nextFontCSS)
		}
	}
	rep.Files = append(rep.Files, lf.pending...)
	for _, u := range lf.preload {
		rep.headLinks = append(rep.headLinks, `<link rel="preload" href="`+u+`" as="font" type="font/woff2" crossorigin>`)
	}
	if len(fonts) == 0 && !lf.used() {
		return
	}

	for exp := range helperUse {
		gf.add(googleFontSpec{family: googleFamilyName(exp), variable: "--font-" + fontSlug(exp)})
	}
	var css strings.Builder
	names := make([]string, 0, len(fonts))
	for name := range fonts {
		names = append(names, name)
	}
	sort.Strings(names)
	sort.Slice(gf.order, func(i, j int) bool { return gf.order[i].id < gf.order[j].id })
	imports := map[string]bool{}
	var selfHostedCSS strings.Builder
	var selfHostedFiles []PlannedFile
	var selfHostedPreloads []string
	anyRemoteGoogle := false
	for _, o := range gf.order {
		if !imports[o.url] {
			imports[o.url] = true
			if localCSS, files, preloads, ok := selfHostGoogleFont(o.url, o.id); ok {
				selfHostedCSS.WriteString(localCSS)
				if !strings.HasSuffix(localCSS, "\n") {
					selfHostedCSS.WriteString("\n")
				}
				selfHostedFiles = append(selfHostedFiles, files...)
				selfHostedPreloads = append(selfHostedPreloads, preloads...)
			} else {
				anyRemoteGoogle = true
				fmt.Fprintf(&css, "@import url(%q);\n", o.url)
			}
		}
	}
	if selfHostedCSS.Len() > 0 {
		css.WriteString("\n/* Google fonts self-hosted into public/" + publicFontDir + ". */\n")
		css.WriteString(selfHostedCSS.String())
	}
	rep.Files = append(rep.Files, selfHostedFiles...)
	for _, u := range selfHostedPreloads {
		rep.headLinks = append(rep.headLinks, `<link rel="preload" href="`+u+`" as="font" type="font/woff2" crossorigin>`)
	}
	if len(gf.order) > 0 {
		css.WriteString("\n/* Google fonts loaded by the migration helper. */\n")
	}
	faces := map[string]bool{}
	for _, o := range gf.order {
		if o.face != nil && !faces[o.face.name] {
			faces[o.face.name] = true
			css.WriteString(o.face.css())
		}
	}
	for _, o := range gf.order {
		css.WriteString(o.css())
	}
	if lf.used() {
		if len(gf.order) > 0 {
			css.WriteString("\n")
		}
		css.WriteString("/* Local and geist fonts, self-hosted from public/" + publicFontDir + ". */\n")
		css.WriteString(lf.css.String())
	}

	var helper strings.Builder
	helper.WriteString("import \"./next-fonts.css\";\n\n")
	helper.WriteString("function __krateFont(family: string): any {\n")
	helper.WriteString("  const slug = family.toLowerCase().replace(/[^a-z0-9]+/g, \"-\").replace(/^-|-$/g, \"\");\n")
	helper.WriteString("  return (_options?: any) => ({\n")
	helper.WriteString("    className: \"krate-font-\" + slug,\n")
	helper.WriteString("    variable: \"krate-font-\" + slug + \"-variable\",\n")
	helper.WriteString("    style: { fontFamily: family },\n")
	helper.WriteString("  });\n")
	helper.WriteString("}\n\n")
	for _, name := range names {
		fmt.Fprintf(&helper, "export const %s = __krateFont(%q);\n", name, googleFamilyName(name))
	}

	if len(names) > 0 {
		for i := range rep.Files {
			f := &rep.Files[i]
			src := string(f.Content)
			if !strings.Contains(src, "next/font/google") {
				continue
			}
			rel := relativeModulePath(f.Target, nextFontHelper)
			src = replaceModule(src, "next/font/google", rel)
			f.Content = []byte(src)
			f.Rewrites = append(f.Rewrites, "rewrote next/font imports to generated helper")
			f.Dependencies = append(f.Dependencies, nextFontHelper, nextFontCSS)
		}
	}
	for _, f := range rep.Files {
		if f.Target == nextFontHelper {
			rep.Warnings = append(rep.Warnings, "next-font helper already planned; next/font imports use it")
			return
		}
	}
	rep.Files = append(rep.Files, PlannedFile{Kind: KindAsset, Target: nextFontCSS, Content: []byte(css.String()), Rewrites: []string{"generated font CSS"}})
	if len(names) > 0 {
		rep.Files = append(rep.Files, PlannedFile{Kind: KindAsset, Target: nextFontHelper, Content: []byte(helper.String()), Rewrites: []string{"generated next/font helper"}})
		if anyRemoteGoogle {
			rep.Warnings = append(rep.Warnings, "next/font/google fonts load from fonts.googleapis.com at runtime (the migrator does not download font files, unlike next/font which self-hosts them); to self-host, download the font files, declare them with @font-face in src/migrated/next-fonts.css (or migrate to next/font/local) and remove the @import lines")
			rep.headLinks = append(rep.headLinks, `<link rel="preconnect" href="https://fonts.googleapis.com">`, `<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>`)
		}
		noFace := []string{}
		for _, o := range gf.order {
			if o.face == nil && !o.spec.noAdjust {
				noFace = append(noFace, o.spec.family)
			}
		}
		if len(noFace) > 0 {
			rep.Manual = append(rep.Manual, ManualItem{
				Source:   nextFontCSS,
				Reason:   "next/font adds a metric-adjusted fallback face and preloads the font files; the migration could not write the fallback face for " + strings.Join(noFace, ", ") + " (the project has no next package with font metrics) and does not preload files it has not downloaded",
				Hint:     "for each family add a face that takes the same space as the web font, so text does not jump when it arrives: @font-face { font-family: \"Inter Fallback\"; src: local(\"Arial\"); size-adjust: 107%; ascent-override: 90%; descent-override: 22%; line-gap-override: 0%; } (Times New Roman for a serif family; take the numbers from the font's metrics, for example with capsize) and list it after the family in the font stack; once the files are self-hosted add <link rel=\"preload\" as=\"font\" type=\"font/woff2\" crossorigin href=\"/fonts/Inter.woff2\"> to the head config",
				Severity: SeverityAdvisory,
			})
		}
	}
}

// insertImportAfterDirective adds line to the top of src, below any directive
// prologue ("use client", "use server", "use strict"), so a directive stays the
// first statement.
func insertImportAfterDirective(src, line string) string {
	at := directivePrologueEnd(src)
	return src[:at] + line + src[at:]
}

// directivePrologueEnd returns the offset just past the last directive line at
// the top of src, skipping comments and blank lines before and between them.
// It returns 0 when src has no directive, or the end of a leading #! line.
func directivePrologueEnd(src string) int {
	end, i := 0, 0
	if strings.HasPrefix(src, "#!") {
		if n := strings.IndexByte(src, '\n'); n >= 0 {
			end, i = n+1, n+1
		} else {
			return len(src)
		}
	}
	for i < len(src) {
		switch {
		case src[i] == ' ' || src[i] == '\t' || src[i] == '\r' || src[i] == '\n':
			i++
		case strings.HasPrefix(src[i:], "//"):
			n := strings.IndexByte(src[i:], '\n')
			if n < 0 {
				return end
			}
			i += n + 1
		case strings.HasPrefix(src[i:], "/*"):
			n := strings.Index(src[i+2:], "*/")
			if n < 0 {
				return end
			}
			i += n + 4
		case src[i] == '"' || src[i] == '\'':
			q := src[i]
			j := i + 1
			for j < len(src) && src[j] != q && src[j] != '\n' && src[j] != '\\' {
				j++
			}
			if j >= len(src) || src[j] != q {
				return end
			}
			j++
			for j < len(src) && (src[j] == ' ' || src[j] == '\t') {
				j++
			}
			if j < len(src) && src[j] == ';' {
				j++
			}
			for j < len(src) && (src[j] == ' ' || src[j] == '\t' || src[j] == '\r') {
				j++
			}
			if j < len(src) && src[j] != '\n' {
				return end
			}
			if j < len(src) {
				j++
			}
			end, i = j, j
		default:
			return end
		}
	}
	return end
}

func fontSlug(name string) string {
	s := strings.ToLower(name)
	var b strings.Builder
	lastDash := false
	for _, r := range s {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
			lastDash = false
		} else if !lastDash {
			b.WriteByte('-')
			lastDash = true
		}
	}
	return strings.Trim(b.String(), "-")
}
