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
