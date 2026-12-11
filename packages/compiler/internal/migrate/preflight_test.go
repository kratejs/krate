package migrate

import (
	"strings"
	"testing"
)

func TestComputePreflightEmptyAndNil(t *testing.T) {
	t.Parallel()
	for _, rep := range []*Report{nil, {}} {
		got := ComputePreflight(rep)
		if got.Routes.Total != 0 || got.Routes.AutoPercent != 0 {
			t.Errorf("empty routes = %+v, want all zero", got.Routes)
		}
		if got.Files.Total != 0 || got.Files.Create != 0 || got.Files.Overwrite != 0 {
			t.Errorf("empty files = %+v, want all zero", got.Files)
		}
		if got.ManualTotal != 0 || got.BlockerCount != 0 || got.AdvisoryCount != 0 {
			t.Errorf("empty manual counts = total:%d blocker:%d advisory:%d", got.ManualTotal, got.BlockerCount, got.AdvisoryCount)
		}
		if len(got.Blockers) != 0 || len(got.Advisories) != 0 {
			t.Errorf("expected no groups, got blockers=%v advisories=%v", got.Blockers, got.Advisories)
		}
	}
	text := FormatPreflight(ComputePreflight(&Report{}))
	if !strings.Contains(text, "routes: 0\n") || !strings.Contains(text, "manual: 0 item(s)\n") {
		t.Errorf("unexpected empty format:\n%s", text)
	}
	if strings.Contains(text, "blockers:") || strings.Contains(text, "advisory:") {
		t.Errorf("empty report should omit group headers:\n%s", text)
	}
}

func TestAutoPercentRounding(t *testing.T) {
	t.Parallel()
	cases := []struct {
		auto  int
		total int
		want  int
	}{
		{0, 0, 0},
		{0, 5, 0},
		{5, 5, 100},
		{1, 2, 50},
		{1, 3, 33},
		{2, 3, 67},
		{1, 6, 17},
		{5, 6, 83},
		{199, 200, 99},
		{1, 200, 1},
	}
	for _, tc := range cases {
		if got := autoPercent(tc.auto, tc.total); got != tc.want {
			t.Errorf("autoPercent(%d, %d) = %d, want %d", tc.auto, tc.total, got, tc.want)
		}
	}
}

func TestComputePreflightMixedStatusesAndRanking(t *testing.T) {
	t.Parallel()
	rep := &Report{
		Files: []PlannedFile{
			{Target: "src/pages/index.tsx", Source: "pages/index.tsx"},
			{Target: "src/pages/a.tsx", Source: "pages/a.tsx"},
			{Target: "src/pages/b.tsx", Source: "pages/b.tsx", Overwrites: true},
			{Target: "src/pages/c.tsx", Source: "pages/c.tsx", Overwrites: true},
			{Target: "krate.config.ts"},
		},
		Routes: []Route{
			{Route: "/", Source: "pages/index.tsx", Status: "auto"},
			{Route: "/a", Source: "pages/a.tsx", Status: "manual"},
			{Route: "/b", Source: "pages/b.tsx", Status: "manual"},
			{Route: "/c", Source: "pages/c.tsx", Status: "conflict"},
			{Route: "/d", Source: "pages/d.tsx", Status: "auto"},
			{Route: "/e", Source: "pages/e.tsx", Status: "auto"},
		},
		Manual: []ManualItem{
			// 3 files, 0 routes -> ranks #1 by FileCount.
			{Source: "components/one.tsx", Reason: "<Image> gets a src that is not a literal string: details"},
			{Source: "components/two.tsx", Reason: "<NextImage> gets a src that is not a literal string: details"},
			{Source: "components/three.tsx", Reason: "<Image> gets a src that is not a literal string: details"},
			// 2 files, 2 routes -> ranks #2 (beats 2 files, 0 routes via RouteCount).
			{Source: "pages/a.tsx", Reason: "getStaticProps is not supported; use build-time data or createResource"},
			{Source: "pages/b.tsx", Reason: "getStaticProps is not supported; use build-time data or createResource"},
			// 2 files, 0 routes -> ranks #3.
			{Source: "lib/a.ts", Reason: "import from next-auth/adapters is not ported"},
			{Source: "lib/b.ts", Reason: "import from next-auth/adapters is not ported"},
			// 1 file, 0 routes, 3 items -> ranks #4 (beats 1 file, 0 routes, 1 item via Count).
			{Source: "next.config.js", Reason: "basePath is computed and was not translated"},
			{Source: "next.config.js", Reason: "pageExtensions is not translated"},
			{Source: "next.config.js", Reason: "the webpack hook is not translated"},
			// 1 file, 0 routes, 1 item each -> alphabetical tie-break ("custom beta" vs "custom alpha").
			{Source: "src/z.ts", Reason: "custom beta reason"},
			{Source: "src/a.ts", Reason: "custom alpha reason"},
			// Advisories.
			{Source: "package.json", Reason: "dependencies changed in package.json and are not installed yet", Severity: SeverityAdvisory},
			{Source: "tailwind.config.js", Reason: "Tailwind v3 project (tailwindcss 3.4.0): details", Severity: SeverityAdvisory},
		},
		Warnings: []string{"w1", "w2"},
		Info:     []string{"i1"},
	}

	got := ComputePreflight(rep)

	if got.Routes != (RouteSummary{Total: 6, Auto: 3, Manual: 2, Conflict: 1, AutoPercent: 50}) {
		t.Errorf("Routes = %+v", got.Routes)
	}
	if got.Files != (FileSummary{Total: 5, Create: 3, Overwrite: 2}) {
		t.Errorf("Files = %+v", got.Files)
	}
	if got.ManualTotal != 14 || got.BlockerCount != 12 || got.AdvisoryCount != 2 {
		t.Errorf("manual counts = total:%d blocker:%d advisory:%d", got.ManualTotal, got.BlockerCount, got.AdvisoryCount)
	}
	if got.Warnings != 2 || got.Info != 1 {
		t.Errorf("warnings/info = %d/%d", got.Warnings, got.Info)
	}

	wantOrder := []string{
		"dynamic <Image> src",
		"getStaticProps",
		"next-auth",
		"next.config untranslated options",
		"custom alpha reason",
		"custom beta reason",
	}
	if len(got.Blockers) != len(wantOrder) {
		t.Fatalf("Blockers len = %d, want %d: %+v", len(got.Blockers), len(wantOrder), got.Blockers)
	}
	for i, want := range wantOrder {
		if got.Blockers[i].Kind != want {
			t.Errorf("Blockers[%d].Kind = %q, want %q (all: %+v)", i, got.Blockers[i].Kind, want, got.Blockers)
		}
		if got.Blockers[i].Severity != SeverityBlocker {
			t.Errorf("Blockers[%d].Severity = %q, want blocker", i, got.Blockers[i].Severity)
		}
	}
	if got.Blockers[0].FileCount != 3 || got.Blockers[0].Count != 3 {
		t.Errorf("dynamic <Image> src counts = %+v", got.Blockers[0])
	}
	if got.Blockers[1].RouteCount != 2 || got.Blockers[1].FileCount != 2 {
		t.Errorf("getStaticProps counts = %+v", got.Blockers[1])
	}
	if got.Blockers[3].FileCount != 1 || got.Blockers[3].Count != 3 {
		t.Errorf("next.config counts = %+v", got.Blockers[3])
	}

	if len(got.Advisories) != 2 {
		t.Fatalf("Advisories = %+v, want 2", got.Advisories)
	}
	if got.Advisories[0].Kind != "Tailwind v3 to v4 differences" || got.Advisories[1].Kind != "install updated dependencies" {
		t.Errorf("Advisories order = %+v", got.Advisories)
	}

	formatted := FormatPreflight(got)
	for _, want := range []string{
		"routes: 6 total, 3 auto (50%), 2 manual, 1 conflict",
		"files: 5 planned (3 create, 2 overwrite)",
		"manual: 14 item(s) (12 blocker, 2 advisory)",
		"1. dynamic <Image> src - 3 files (components/one.tsx, components/three.tsx, components/two.tsx)",
		"2. getStaticProps - 2 files, 2 routes (pages/a.tsx, pages/b.tsx)",
		"4. next.config untranslated options - 1 file, 3 items (next.config.js)",
	} {
		if !strings.Contains(formatted, want) {
			t.Errorf("FormatPreflight missing %q:\n%s", want, formatted)
		}
	}
}

func TestFormatPreflightTruncatesFileList(t *testing.T) {
	t.Parallel()
	rep := &Report{
		Manual: []ManualItem{
			{Source: "pages/a.tsx", Reason: "getStaticProps is not supported; x"},
			{Source: "pages/b.tsx", Reason: "getStaticProps is not supported; x"},
			{Source: "pages/c.tsx", Reason: "getStaticProps is not supported; x"},
			{Source: "pages/d.tsx", Reason: "getStaticProps is not supported; x"},
			{Source: "pages/e.tsx", Reason: "getStaticProps is not supported; x"},
		},
	}
	text := FormatPreflight(ComputePreflight(rep))
	if !strings.Contains(text, "(pages/a.tsx, pages/b.tsx, pages/c.tsx, +2 more)") {
		t.Errorf("expected +2 more file truncation:\n%s", text)
	}
}

func TestScanNextPopulatesPreflight(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeNextFile(t, root, "package.json", `{"dependencies":{"next":"15.0.0"}}`)
	writeNextFile(t, root, "pages/index.tsx", `export default function Home() { return <main>Home</main>; }`)
	writeNextFile(t, root, "pages/blog.tsx", `export async function getStaticProps() { return { props: {} }; }
export default function Blog() { return <main>Blog</main>; }`)
	writeNextFile(t, root, "pages/about.tsx", `export default function About() { return <main>About</main>; }`)

	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	if rep.Preflight == nil {
		t.Fatal("ScanNext must populate Report.Preflight")
	}
	if rep.Preflight.Routes.Total != 3 || rep.Preflight.Routes.Auto != 2 || rep.Preflight.Routes.Manual != 1 || rep.Preflight.Routes.AutoPercent != 67 {
		t.Errorf("Routes = %+v, want 3 total / 2 auto / 1 manual / 67%%", rep.Preflight.Routes)
	}
	if rep.Preflight.BlockerCount != 1 || len(rep.Preflight.Blockers) != 1 || rep.Preflight.Blockers[0].Kind != "getStaticProps" {
		t.Errorf("Blockers = %+v (count %d)", rep.Preflight.Blockers, rep.Preflight.BlockerCount)
	}
	if rep.Preflight.AdvisoryCount != 1 || len(rep.Preflight.Advisories) != 1 || rep.Preflight.Advisories[0].Kind != "install updated dependencies" {
		t.Errorf("Advisories = %+v (count %d)", rep.Preflight.Advisories, rep.Preflight.AdvisoryCount)
	}
}
