package migrate

import (
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

const nextIntlHint = "see the next-intl section of the Next.js migration guide"

var (
	nextIntlServerImport = regexp.MustCompile(`(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+["']next-intl/server["']`)
	nextIntlProviderTag  = regexp.MustCompile(`<NextIntlClientProvider\b((?:[^>"'{}]|"[^"]*"|'[^']*'|\{[^{}]*\})*)>`)
	nextIntlModule       = regexp.MustCompile(`["'](next-intl(?:/[a-z]+)?|next/root-params)["']`)
	nextIntlPluginCall   = regexp.MustCompile(`\bcreateNextIntlPlugin\b`)
	nextIntlHookImport   = regexp.MustCompile(`(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?\{([^}]*)\}[ \t]*from[ \t]+["']next-intl["']`)
	nextIntlHookNames    = map[string]bool{"useLocale": true, "useTranslations": true, "useFormatter": true, "useMessages": true, "useNow": true, "useTimeZone": true}
	useClientFirst       = regexp.MustCompile(`^\s*(?://[^\n]*\n\s*|/\*[\s\S]*?\*/\s*)*["']use client["']`)
)

// flagNextIntl reports the next-intl setup Krate does not load. next-intl's
// server APIs read src/i18n/request.ts through the next.config plugin's
// next-intl/config alias and the locale through its middleware header; neither
// exists under Krate, so the build succeeds and pages fail at request time.
func flagNextIntl(abs string, rep *Report) {
	data, err := os.ReadFile(filepath.Join(abs, "package.json"))
	if err != nil || !strings.Contains(string(data), `"next-intl"`) {
		return
	}
	contents := map[string]string{}
	for _, f := range rep.Files {
		if f.Source != "" && len(f.Content) > 0 && f.Kind != KindPackage && f.Kind != KindPublic {
			contents[f.Source] = string(f.Content)
		}
	}
	count := 0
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
		if _, ok := contents[rel]; ok || !isModuleSource(rel) {
			return nil
		}
		if count++; count > 20000 {
			return filepath.SkipAll
		}
		if b, err := os.ReadFile(p); err == nil && nextIntlModule.Match(b) {
			contents[rel] = string(b)
		}
		return nil
	})
	files := make([]string, 0, len(contents))
	for f := range contents {
		files = append(files, f)
	}
	sort.Strings(files)
	add := func(source, reason string) {
		rep.Manual = append(rep.Manual, ManualItem{Source: source, Reason: reason, Hint: nextIntlHint})
	}
	for _, source := range files {
		src := contents[source]
		if strings.HasPrefix(filepath.Base(source), "next.config.") {
			if nextIntlPluginCall.MatchString(src) {
				add(source, "the next-intl plugin (createNextIntlPlugin) is not migrated: it points next-intl/config at the request config (src/i18n/request.ts), which getTranslations, getLocale and getMessages from next-intl/server need, so they fail at request time under Krate")
			}
			continue
		}
		if !nextIntlModule.MatchString(src) {
			continue
		}
		for _, m := range nextIntlServerImport.FindAllStringSubmatch(src, -1) {
			var names []string
			for _, spec := range strings.Split(m[1], ",") {
				name := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(spec), "type "))
				if a, _, ok := strings.Cut(name, " as "); ok {
					name = strings.TrimSpace(a)
				}
				if name != "" {
					names = append(names, name)
				}
			}
			if len(names) == 0 {
				continue
			}
			if len(names) == 1 && names[0] == "getRequestConfig" {
				add(source, "getRequestConfig from next-intl/server is the request config that only the next-intl plugin loads; Krate never calls it, so load the messages (import(`../messages/${locale}.json`)) where the layout renders NextIntlClientProvider")
				continue
			}
			add(source, strings.Join(names, ", ")+" from next-intl/server need the next-intl request config and the locale the next-intl middleware sets, neither of which Krate provides, so they fail at request time (for example with \"`getLocale` is not supported in Client Components\"); use createTranslator({ locale, messages, namespace }) from next-intl with the locale from params")
		}
		if !useClientFirst.MatchString(src) {
			for _, m := range nextIntlHookImport.FindAllStringSubmatch(src, -1) {
				var hooks []string
				for _, spec := range strings.Split(m[1], ",") {
					name := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(spec), "type "))
					if a, _, ok := strings.Cut(name, " as "); ok {
						name = strings.TrimSpace(a)
					}
					if nextIntlHookNames[name] {
						hooks = append(hooks, name)
					}
				}
				if len(hooks) > 0 {
					add(source, strings.Join(hooks, ", ")+" from next-intl are React hooks: in a module without \"use client\" that renders in a server component the build fails with KR8013; mark the module \"use client\" and pass locale and messages through NextIntlClientProvider, or compute the strings in the server component with createTranslator({ locale, messages, namespace })")
					break
				}
			}
		}
		if strings.Contains(src, "next/root-params") {
			add(source, "next/root-params has no Krate equivalent; read the segment from the page or layout params (await params).locale")
		}
		for _, m := range nextIntlProviderTag.FindAllStringSubmatch(src, -1) {
			attrs := m[1]
			if !regexp.MustCompile(`\blocale\s*=`).MatchString(attrs) || !regexp.MustCompile(`\bmessages\s*=`).MatchString(attrs) {
				add(source, "<NextIntlClientProvider> without locale and messages props takes them from the next-intl request config, which Krate does not load; pass locale={...} and messages={...}")
				break
			}
		}
		if regexp.MustCompile(`["']next-intl/middleware["']`).MatchString(src) {
			add(source, "createMiddleware from next-intl/middleware runs on next/server and its locale redirects and rewrites are not ported; write the locale redirect (for example / to /<defaultLocale>) as Krate middleware")
		}
		if regexp.MustCompile(`["']next-intl/navigation["']`).MatchString(src) {
			add(source, "createNavigation from next-intl/navigation wraps next/link and next/navigation, which pull the next package into the build; use Krate's <Link> and the @krate/runtime navigation hooks with the locale prefix")
		}
	}
}
