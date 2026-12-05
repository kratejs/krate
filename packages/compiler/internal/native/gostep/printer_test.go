package gostep

import (
	"bytes"
	"strings"
	"testing"
	"time"
)

type fakeClock struct{ t time.Time }

func (c *fakeClock) Now() time.Time          { return c.t }
func (c *fakeClock) Advance(d time.Duration) { c.t = c.t.Add(d) }

func newTestPrinter(tty bool) (*Printer, *fakeClock, *bytes.Buffer) {
	clk := &fakeClock{t: time.Unix(1000, 0)}
	var buf bytes.Buffer
	return &Printer{W: &buf, TTY: tty, Now: clk.Now}, clk, &buf
}

func TestPrinterNonTTY(t *testing.T) {
	p, clk, buf := newTestPrinter(false)
	p.Begin("Compiling the Go host (linux/amd64)", "first build can take a few minutes", "compiling the Go host", "packages")
	clk.Advance(5 * time.Second)
	p.Tick(10)
	if strings.Contains(buf.String(), "still") {
		t.Fatalf("a line before the interval:\n%s", buf.String())
	}
	clk.Advance(10 * time.Second)
	p.Tick(40)
	clk.Advance(5 * time.Second)
	p.Tick(41) // too soon after the last line
	clk.Advance(30 * time.Second)
	p.Tick(120)
	p.End(true, 120)
	want := "  > Compiling the Go host (linux/amd64) (first build can take a few minutes)\n" +
		"    still compiling the Go host, 15s (40 packages so far)\n" +
		"    still compiling the Go host, 50s (120 packages so far)\n" +
		"    done in 50s (120 packages)\n"
	if buf.String() != want {
		t.Errorf("got:\n%s\nwant:\n%s", buf.String(), want)
	}
	if strings.ContainsAny(buf.String(), "\x1b\r") {
		t.Error("non-TTY output has control characters")
	}
}

func TestPrinterTTY(t *testing.T) {
	p, clk, buf := newTestPrinter(true)
	p.Begin("Go modules", "", "downloading Go modules", "modules")
	clk.Advance(500 * time.Millisecond)
	p.Tick(0) // under a second: nothing drawn yet
	clk.Advance(12 * time.Second)
	p.Tick(7)
	clk.Advance(75 * time.Second)
	p.Tick(31)
	p.End(true, 31)
	want := "  > Go modules\n" +
		"\r    13s  7 modules\x1b[K" +
		"\r    1m28s  31 modules\x1b[K" +
		"\r\x1b[K" +
		"    done in 1m28s (31 modules)\n"
	if buf.String() != want {
		t.Errorf("got %q\nwant %q", buf.String(), want)
	}
}

func TestPrinterFastStepIsQuiet(t *testing.T) {
	for _, tty := range []bool{false, true} {
		p, clk, buf := newTestPrinter(tty)
		p.Begin("Go modules", "", "downloading", "modules")
		clk.Advance(time.Second)
		p.End(true, 3)
		if buf.String() != "  > Go modules\n" {
			t.Errorf("tty=%v: got %q", tty, buf.String())
		}
	}
}

func TestPrinterFailureHasNoDoneLine(t *testing.T) {
	p, clk, buf := newTestPrinter(true)
	p.Begin("Go modules", "", "downloading", "modules")
	clk.Advance(20 * time.Second)
	p.Tick(1)
	p.End(false, 1)
	if strings.Contains(buf.String(), "done") {
		t.Errorf("failed step reported done: %q", buf.String())
	}
	if !strings.HasSuffix(buf.String(), "\r\x1b[K") {
		t.Errorf("live line not cleared: %q", buf.String())
	}
}

func TestPrinterLazy(t *testing.T) {
	p, clk, buf := newTestPrinter(false)
	p.Lazy = true
	p.Begin("Compiling Go dependencies", "slow", "compiling Go dependencies", "")
	clk.Advance(time.Second)
	p.Tick(0)
	p.End(true, 0)
	if buf.Len() != 0 {
		t.Fatalf("a quick lazy step printed %q", buf.String())
	}
	p.Begin("Compiling Go dependencies", "slow", "compiling Go dependencies", "")
	clk.Advance(3 * time.Second)
	p.Tick(0)
	clk.Advance(20 * time.Second)
	p.Tick(0)
	p.End(true, 0)
	want := "  > Compiling Go dependencies (slow)\n    still compiling Go dependencies, 23s\n    done in 23s\n"
	if buf.String() != want {
		t.Errorf("got:\n%s\nwant:\n%s", buf.String(), want)
	}
}

func TestFormatDuration(t *testing.T) {
	for d, want := range map[time.Duration]string{0: "0s", 47 * time.Second: "47s", 125 * time.Second: "2m05s"} {
		if got := FormatDuration(d); got != want {
			t.Errorf("%v: got %q want %q", d, got, want)
		}
	}
}

func TestPackageLines(t *testing.T) {
	for line, want := range map[string]bool{
		"github.com/x/y/z": true, "internal/cpu": true, "fmt": true,
		"# example.com/app": false, "./main.go:3:1: syntax error": false,
		"go: downloading x v1": false, "": false, "undefined: foo": false,
	} {
		if got := IsPackageLine(line); got != want {
			t.Errorf("IsPackageLine(%q) = %v", line, got)
		}
	}
	out := "github.com/x/y\n# example.com/app\n./main.go:3:1: boom\n"
	if got := StripPackageLines(out); got != "# example.com/app\n./main.go:3:1: boom" {
		t.Errorf("got %q", got)
	}
}
