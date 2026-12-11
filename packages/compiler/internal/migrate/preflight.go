package migrate

import (
	"fmt"
	"path/filepath"
	"sort"
	"strings"
)

// ManualSeverity classifies whether a ManualItem can block a working build or
// is an advisory follow-up note. Empty defaults to SeverityBlocker so new call
// sites stay conservative unless they explicitly opt into SeverityAdvisory.
type ManualSeverity string

const (
	SeverityBlocker  ManualSeverity = "blocker"
	SeverityAdvisory ManualSeverity = "advisory"
)

// PreflightSummary aggregates a migration Report into route readiness, planned
// file counts, and ranked manual follow-up groups.
type PreflightSummary struct {
	Routes        RouteSummary  `json:"routes"`
	Files         FileSummary   `json:"files"`
	ManualTotal   int           `json:"manualTotal"`
	BlockerCount  int           `json:"blockerCount"`
	AdvisoryCount int           `json:"advisoryCount"`
	Blockers      []ManualGroup `json:"blockers,omitempty"`
	Advisories    []ManualGroup `json:"advisories,omitempty"`
	Warnings      int           `json:"warnings"`
	Info          int           `json:"info"`
}

// RouteSummary counts migrated routes by status.
type RouteSummary struct {
	Total       int `json:"total"`
	Auto        int `json:"auto"`
	Manual      int `json:"manual"`
	Conflict    int `json:"conflict"`
	AutoPercent int `json:"autoPercent"`
}

// FileSummary counts planned file creations and overwrites.
type FileSummary struct {
	Total     int `json:"total"`
	Create    int `json:"create"`
	Overwrite int `json:"overwrite"`
}

// ManualGroup aggregates ManualItems that share a kind and severity.
type ManualGroup struct {
	Kind       string         `json:"kind"`
	Severity   ManualSeverity `json:"severity"`
	Count      int            `json:"count"`
	RouteCount int            `json:"routeCount,omitempty"`
	FileCount  int            `json:"fileCount"`
	Files      []string       `json:"files,omitempty"`
}

func effectiveSeverity(s ManualSeverity) ManualSeverity {
	if s == SeverityAdvisory {
		return SeverityAdvisory
	}
	return SeverityBlocker
}

// ComputePreflight summarizes a migration Report without mutating it.
func ComputePreflight(rep *Report) *PreflightSummary {
	out := &PreflightSummary{}
	if rep == nil {
		return out
	}

	routesBySource := map[string]int{}
	for _, r := range rep.Routes {
		out.Routes.Total++
		switch r.Status {
		case "auto":
			out.Routes.Auto++
		case "manual":
			out.Routes.Manual++
		case "conflict":
			out.Routes.Conflict++
		}
		if r.Source != "" {
			routesBySource[r.Source]++
		}
	}
	out.Routes.AutoPercent = autoPercent(out.Routes.Auto, out.Routes.Total)

	out.Files.Total = len(rep.Files)
	for _, f := range rep.Files {
		if f.Overwrites {
			out.Files.Overwrite++
		}
	}
	out.Files.Create = out.Files.Total - out.Files.Overwrite

	out.Warnings = len(rep.Warnings)
	out.Info = len(rep.Info)
	out.ManualTotal = len(rep.Manual)

	type groupKey struct {
		severity ManualSeverity
		kind     string
	}
	type acc struct {
		count int
		files map[string]bool
	}
	groups := map[groupKey]*acc{}
	for _, m := range rep.Manual {
		sev := effectiveSeverity(m.Severity)
		if sev == SeverityAdvisory {
			out.AdvisoryCount++
		} else {
			out.BlockerCount++
		}
		key := groupKey{severity: sev, kind: classifyManualKind(m)}
		a := groups[key]
		if a == nil {
			a = &acc{files: map[string]bool{}}
			groups[key] = a
		}
		a.count++
		if m.Source != "" {
			a.files[m.Source] = true
		}
	}

	for key, a := range groups {
		files := make([]string, 0, len(a.files))
		routeCount := 0
		for f := range a.files {
			files = append(files, f)
			routeCount += routesBySource[f]
		}
		sort.Strings(files)
		g := ManualGroup{
			Kind:       key.kind,
			Severity:   key.severity,
			Count:      a.count,
			RouteCount: routeCount,
			FileCount:  len(files),
			Files:      files,
		}
		if key.severity == SeverityAdvisory {
			out.Advisories = append(out.Advisories, g)
		} else {
			out.Blockers = append(out.Blockers, g)
		}
	}

	rankManualGroups(out.Blockers)
	rankManualGroups(out.Advisories)
	return out
}

// autoPercent returns the rounded percentage of auto routes, never claiming
// 100% when any route still needs work or 0% when at least one route is auto.
func autoPercent(auto, total int) int {
	if total <= 0 || auto <= 0 {
		return 0
	}
	if auto >= total {
		return 100
	}
	pct := (auto*200 + total) / (2 * total)
	if pct >= 100 {
		return 99
	}
	if pct <= 0 {
		return 1
	}
	return pct
}

func rankManualGroups(groups []ManualGroup) {
	sort.Slice(groups, func(i, j int) bool {
		if groups[i].FileCount != groups[j].FileCount {
			return groups[i].FileCount > groups[j].FileCount
		}
		if groups[i].RouteCount != groups[j].RouteCount {
			return groups[i].RouteCount > groups[j].RouteCount
		}
		if groups[i].Count != groups[j].Count {
			return groups[i].Count > groups[j].Count
		}
		return groups[i].Kind < groups[j].Kind
	})
}

// classifyManualKind maps a ManualItem's reason and source to a short,
// stable label so repeated findings across files group together. Unrecognized
// reasons fall back to their verbatim text.
func classifyManualKind(m ManualItem) string {
	r := m.Reason
	base := filepath.Base(filepath.ToSlash(m.Source))

	switch {
	case strings.Contains(r, "next-intl") || strings.Contains(r, "<NextIntlClientProvider>"):
		return "next-intl"
	case strings.Contains(r, "next-auth") || strings.Contains(r, "NextAuth(") || strings.Contains(r, "NextAuth config"):
		return "next-auth"
	case strings.HasPrefix(r, "getStaticProps "):
		return "getStaticProps"
	case strings.HasPrefix(r, "getServerSideProps "):
		return "getServerSideProps"
	case strings.HasPrefix(r, "Pages Router _document"):
		return "Pages Router _document"
	case strings.HasPrefix(r, "Pages Router _app"):
		return "Pages Router _app"
	case strings.HasPrefix(r, "special Pages Router file"):
		return "Pages Router special file"
	case strings.Contains(r, "gets a src that is not a literal string"):
		return "dynamic <Image> src"
	case strings.Contains(r, "next/legacy/image"):
		return "next/legacy/image"
	case strings.Contains(r, "from next/image") || strings.HasPrefix(r, "StaticImageData") || strings.HasPrefix(r, "getImageProps") || strings.HasPrefix(r, "custom image loaders"):
		return "next/image unsupported API"
	case strings.Contains(r, "an SVG import is the file URL in Krate"):
		return "SVG component import"
	case strings.HasPrefix(r, `inline "use server" function`):
		return `inline "use server" in "use client"`
	case strings.HasPrefix(r, `"use cache" is not supported`):
		return `"use cache" directive`
	case strings.Contains(r, "next/cache"):
		return "next/cache unsupported import"
	case strings.Contains(r, "next/navigation") ||
		strings.HasPrefix(r, "RedirectType ") ||
		strings.HasPrefix(r, "unstable_rethrow ") ||
		strings.HasPrefix(r, "useServerInsertedHTML ") ||
		strings.HasPrefix(r, "useLinkStatus ") ||
		strings.HasPrefix(r, "ReadonlyURLSearchParams "):
		return "next/navigation unsupported import"
	case strings.Contains(r, "next/headers"):
		return "next/headers unsupported import"
	case strings.Contains(r, "next/server"):
		return "next/server helpers"
	case strings.Contains(r, "next/dynamic"):
		return "next/dynamic"
	case strings.Contains(r, "next/script"):
		return "next/script"
	case strings.Contains(r, "next/router") || strings.Contains(r, "next/error") || strings.HasPrefix(r, "withRouter("):
		return "next/router / next/error"
	case strings.Contains(r, "next/root-params"):
		return "next/root-params"
	case strings.HasPrefix(r, "next/font adds a metric-adjusted fallback face"):
		return "next/font fallback metrics"
	case strings.Contains(r, "next/font"):
		return "next/font"
	case strings.HasPrefix(r, "Tailwind v3 project"):
		return "Tailwind v3 to v4 differences"
	case strings.HasPrefix(r, "Tailwind @plugin"):
		return "Tailwind JS @plugin"
	case strings.HasPrefix(r, "contentlayer generates"):
		return "contentlayer build step"
	case r == "dependencies changed in package.json and are not installed yet":
		return "install updated dependencies"
	case r == "Next.js dependencies and scripts are still present":
		return "package.json not updated"
	case strings.Contains(r, "when preact is not installed"):
		return "missing preact dependency"
	case strings.Contains(r, "which is not a dependency yet"):
		return "missing @krate package dependency"
	case strings.HasPrefix(r, "framer-motion stays"):
		return "framer-motion kept as island"
	case strings.HasPrefix(r, "react-konva stays"):
		return "react-konva kept as island"
	case strings.HasPrefix(r, "@react-three/fiber stays"):
		return "@react-three/fiber kept as island"
	case strings.HasPrefix(r, "lenis:"):
		return "lenis smooth scroll"
	case strings.HasPrefix(r, "security headers (CSP, HSTS"):
		return "next.config security headers"
	case strings.HasPrefix(r, "next.config env ") || strings.HasPrefix(r, "env is not a static string map") || strings.HasPrefix(r, "loadEnvConfig("):
		return "next.config env"
	case strings.HasPrefix(r, "redirects[") || strings.HasPrefix(r, "rewrites[") || strings.HasPrefix(r, "rewrites.") || strings.HasPrefix(r, "headers["):
		return "next.config redirects/rewrites/headers"
	case strings.HasPrefix(r, "transpilePackages lists "):
		return "next.config transpilePackages"
	case strings.Contains(r, "remote images from those hosts will fail the build") || strings.Contains(r, "images.loader"):
		return "next.config images"
	case strings.HasPrefix(base, "next.config.") || strings.HasPrefix(r, "next.config ") || strings.HasPrefix(r, "Next.js configuration ") || m.Source == "krate.config.ts":
		return "next.config untranslated options"
	case strings.Contains(r, "middleware") || strings.Contains(r, "proxy.ts and "):
		return "middleware"
	case strings.Contains(r, "which is not migrated and moves to the backup") || strings.Contains(r, "inside a Next route tree that moves to the backup") || strings.HasPrefix(r, "relative import "):
		return "unmigrated local import"
	case strings.HasPrefix(r, "workspace package ") || strings.HasPrefix(r, "tsconfig path alias for "):
		return "external workspace import"
	case strings.Contains(r, "from outside this project") || strings.Contains(r, "outside this project and moves to the backup"):
		return "outside project reference"
	case strings.Contains(r, "parallel-route slot"):
		return "parallel-route special file"
	case strings.HasPrefix(r, "global-error.tsx"):
		return "global-error.tsx"
	case strings.HasPrefix(r, "route handler at the app root") || strings.Contains(r, `output: "static"`):
		return "route handler"
	case strings.HasPrefix(r, "root layout document shell"):
		return "root layout document shell"
	case strings.HasPrefix(r, "route segment config ") || strings.HasPrefix(r, "export const maxDuration"):
		return "route segment config"
	case strings.HasPrefix(r, "generateViewport "):
		return "generateViewport"
	case strings.Contains(r, "instrumentation-client") || strings.HasPrefix(r, "onRequestError "):
		return "instrumentation"
	case strings.Contains(r, "alt text file is not read"):
		return "metadata alt text file"
	case m.Source == "tsconfig.json":
		return "tsconfig.json"
	}
	return r
}

const (
	maxDisplayBlockers   = 8
	maxDisplayAdvisories = 5
	maxDisplayFiles      = 3
)

// FormatPreflight renders a short, plain-text summary block suitable for the
// top of dry-run CLI output.
func FormatPreflight(p *PreflightSummary) string {
	if p == nil {
		return ""
	}
	var b strings.Builder
	b.WriteString("\nPreflight:\n")

	if p.Routes.Total == 0 {
		b.WriteString("  routes: 0\n")
	} else {
		fmt.Fprintf(&b, "  routes: %d total, %d auto (%d%%)", p.Routes.Total, p.Routes.Auto, p.Routes.AutoPercent)
		if p.Routes.Manual > 0 {
			fmt.Fprintf(&b, ", %d manual", p.Routes.Manual)
		}
		if p.Routes.Conflict > 0 {
			fmt.Fprintf(&b, ", %d conflict", p.Routes.Conflict)
		}
		b.WriteByte('\n')
	}

	fmt.Fprintf(&b, "  files: %d planned (%d create, %d overwrite)\n", p.Files.Total, p.Files.Create, p.Files.Overwrite)

	if p.ManualTotal == 0 {
		b.WriteString("  manual: 0 item(s)\n")
	} else {
		fmt.Fprintf(&b, "  manual: %d item(s) (%d blocker, %d advisory)\n", p.ManualTotal, p.BlockerCount, p.AdvisoryCount)
	}

	writeGroupList(&b, "blockers", p.Blockers, maxDisplayBlockers)
	writeGroupList(&b, "advisory", p.Advisories, maxDisplayAdvisories)
	return b.String()
}

func writeGroupList(b *strings.Builder, label string, groups []ManualGroup, limit int) {
	if len(groups) == 0 {
		return
	}
	fmt.Fprintf(b, "  %s:\n", label)
	shown := len(groups)
	if shown > limit {
		shown = limit
	}
	for i := 0; i < shown; i++ {
		g := groups[i]
		fmt.Fprintf(b, "    %d. %s - %s\n", i+1, g.Kind, formatGroupReach(g))
	}
	if len(groups) > shown {
		fmt.Fprintf(b, "    ... and %d more (see Manual follow-up or --json)\n", len(groups)-shown)
	}
}

func formatGroupReach(g ManualGroup) string {
	var parts []string
	if g.FileCount > 0 {
		parts = append(parts, countWord(g.FileCount, "file"))
	}
	if g.RouteCount > 0 {
		parts = append(parts, countWord(g.RouteCount, "route"))
	}
	if g.Count > g.FileCount || g.FileCount == 0 {
		parts = append(parts, countWord(g.Count, "item"))
	}
	reach := strings.Join(parts, ", ")
	if len(g.Files) == 0 {
		return reach
	}
	sample := g.Files
	suffix := ""
	if len(sample) > maxDisplayFiles {
		suffix = fmt.Sprintf(", +%d more", len(sample)-maxDisplayFiles)
		sample = sample[:maxDisplayFiles]
	}
	return fmt.Sprintf("%s (%s%s)", reach, strings.Join(sample, ", "), suffix)
}

func countWord(n int, singular string) string {
	if n == 1 {
		return "1 " + singular
	}
	return fmt.Sprintf("%d %ss", n, singular)
}
