package build

import (
	"bytes"
	"strings"
	"testing"
)

func TestRepeatFilterCountsIdenticalCopies(t *testing.T) {
	var f repeatFilter
	if !f.first("a", "warning A") || f.first("a", "warning A") || f.first("a", "warning A") {
		t.Fatal("only the first copy of a key may pass")
	}
	if !f.first("b", "warning B") {
		t.Fatal("a different key must pass")
	}
	var out bytes.Buffer
	f.flush(&out)
	got := out.String()
	if !strings.Contains(got, "warning A repeated 2 more times") || strings.Contains(got, "warning B") {
		t.Fatalf("summary = %q", got)
	}
	if !f.first("a", "warning A") {
		t.Fatal("flush must forget earlier keys")
	}
}

func TestSummarizeBundleErrorCollapsesUnresolvedModules(t *testing.T) {
	msg := "bundling external React island:\n"
	for _, m := range []string{"crypto", "fs", "net", "tls", "dns", "http", "https", "zlib"} {
		msg += "node_modules/x/index.js:1:1: Could not resolve \"" + m + "\"\n"
	}
	msg += "node_modules/x/index.js:2:1: Could not resolve \"fs\""
	got := summarizeBundleError(msg)
	if strings.Count(got, "Could not resolve") != 0 || !strings.Contains(got, "crypto, fs, net, tls, dns, http and 2 more") {
		t.Fatalf("summary = %q", got)
	}
	if strings.Contains(got, "\n") || len(got) > 250 {
		t.Fatalf("summary should be one short line: %q", got)
	}
	if got := summarizeBundleError("bundling external React island:\nboom"); got != "boom" {
		t.Fatalf("other errors are kept: %q", got)
	}
}

func TestIslandSSRReasonRewordsPreactAsyncText(t *testing.T) {
	r, h := islandSSRReason(`Use "renderToStringAsync" for suspenseful rendering.`, "keep it")
	if strings.Contains(r+h, "renderToStringAsync") || !strings.Contains(h, "force-dynamic") {
		t.Fatalf("reason=%q hint=%q", r, h)
	}
	r, h = islandSSRReason("window is not defined", "keep it")
	if r != "window is not defined" || h != "keep it" {
		t.Fatalf("other failures pass through: %q %q", r, h)
	}
}

func TestFailureRepeatsNamesTheCollapsedPages(t *testing.T) {
	var f failureRepeats
	if !f.first("boom", "a") || f.first("boom", "b") || f.first("boom", "c") || f.first("boom", "d") || f.first("boom", "e") {
		t.Fatal("only the first page with a message is reported in full")
	}
	if !f.first("other", "z") {
		t.Fatal("a different message is reported in full")
	}
	notes := f.flush()
	if len(notes) != 1 || !strings.Contains(notes[0], "4 more pages") || !strings.Contains(notes[0], "b, c, d and 1 more") {
		t.Fatalf("notes = %q", notes)
	}
	if !f.first("boom", "a") || len(f.flush()) != 0 {
		t.Fatal("flush must forget earlier messages")
	}
}

// One broken component in a shared layout fails every statically generated page
// the same way; the build prints the error once and counts the rest.
func TestSharedStaticParamsFailureIsPrintedOnce(t *testing.T) {
	t.Parallel()
	b, _ := setupPrerenderProject(t, map[string]string{
		"src/pages/_layout.tsx": `import Banner from "../components/Banner";
export default function Layout({ children }: any) { return <div><Banner />{children}</div>; }`,
		"src/components/Banner.tsx": `export default function Banner() { return <p>{missingName}</p>; }`,
		"src/pages/index.tsx":       `export default function Home() { return <p>home</p>; }`,
		"src/pages/posts/[slug].tsx": `export function generateStaticParams() { return ["a", "b", "c", "d"].map((slug) => ({ slug })); }
export default function Post({ params }: any) { return <p>{params.slug}</p>; }`,
	}, false)
	logs := builderStderr(b)
	if err := b.BuildAll(); err == nil {
		t.Fatal("the broken layout should fail the build")
	}
	out := logs()
	if n := strings.Count(out, "generateStaticParams page"); n != 1 {
		t.Errorf("the shared failure should be printed once, got %d:\n%s", n, out)
	}
	if !strings.Contains(out, "3 more pages") {
		t.Errorf("the other pages should be counted:\n%s", out)
	}
}
