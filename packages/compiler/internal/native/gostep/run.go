package gostep

import (
	"bytes"
	"fmt"
	"io"
	"os/exec"
	"regexp"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// Config turns progress reporting on. Without one, Run just runs the command
// and captures its output.
type Config struct {
	W       io.Writer
	TTY     bool
	Verbose bool
	Green   string
	Reset   string
	// Now and Interval are for tests; the defaults are time.Now and 1s.
	Now      func() time.Time
	Interval time.Duration
	Every    time.Duration // plain-mode interval between "still" lines
	MinDone  time.Duration
}

var (
	cfgMu  sync.Mutex
	cfg    *Config
	runMu  sync.Mutex
	pkgRe  = regexp.MustCompile(`^[A-Za-z0-9_./~-]+$`)
	dlRe   = regexp.MustCompile(`^go: downloading `)
	nonPkg = regexp.MustCompile(`^(#|go: )`)
)

// Configure installs c (nil disables progress) and returns a function that
// restores the previous configuration.
func Configure(c *Config) func() {
	cfgMu.Lock()
	old := cfg
	cfg = c
	cfgMu.Unlock()
	return func() {
		cfgMu.Lock()
		cfg = old
		cfgMu.Unlock()
	}
}

func current() *Config {
	cfgMu.Lock()
	defer cfgMu.Unlock()
	return cfg
}

// Active reports whether progress reporting is on.
func Active() bool { return current() != nil }

// IsPackageLine reports whether a line of `go build -v` output is a package
// name rather than a diagnostic.
func IsPackageLine(line string) bool {
	line = strings.TrimSpace(line)
	return line != "" && pkgRe.MatchString(line) && !nonPkg.MatchString(line)
}

// IsDownloadLine reports whether a line is a `go: downloading ...` notice.
func IsDownloadLine(line string) bool { return dlRe.MatchString(line) }

// StripPackageLines removes the `go build -v` package lines from output so
// that a failure shows only the compiler's diagnostics.
func StripPackageLines(out string) string {
	var keep []string
	for _, l := range strings.Split(out, "\n") {
		if IsPackageLine(l) {
			continue
		}
		keep = append(keep, l)
	}
	return strings.TrimSpace(strings.Join(keep, "\n"))
}

// Step describes one long-running go command.
type Step struct {
	Label string // phase line, for example "Compiling the Go host"
	Note  string // shown in parentheses after the label
	Doing string // verb phrase for "still ..." lines
	Unit  string // what Count counts, for example "packages"
	// Count reports whether an output line counts as one unit of progress.
	Count func(line string) bool
	// Merge sends stdout and stderr to one stream (the returned stdout).
	Merge bool
	// Lazy prints nothing unless the step runs for more than a couple of
	// seconds.
	Lazy bool
}

// Command renders cmd as a shell-like line for error messages.
func Command(cmd *exec.Cmd) string {
	return strings.Join(cmd.Args, " ")
}

// Run executes cmd under step. It returns the captured stdout and stderr (all
// output in stdout when Merge is set). cmd.Stdout and cmd.Stderr are
// replaced; Stdin, Dir and Env are kept.
func Run(step Step, cmd *exec.Cmd) (stdout, stderr []byte, err error) {
	c := current()
	var out, errb bytes.Buffer
	var n atomic.Int64
	var mu sync.Mutex
	counter := &lineSink{count: step.Count, n: &n}
	var verbose io.Writer
	if c != nil && c.Verbose {
		verbose = &prefixWriter{w: c.W, prefix: "    "}
	}
	mk := func(b *bytes.Buffer, tee bool) io.Writer {
		ws := []io.Writer{&lockedWriter{mu: &mu, w: b}, counter}
		if verbose != nil && tee {
			ws = append(ws, &lockedWriter{mu: &mu, w: verbose})
		}
		return io.MultiWriter(ws...)
	}
	// Stdout of a non-merged step is data (JSON), so only stderr is shown.
	cmd.Stdout = mk(&out, step.Merge)
	if step.Merge {
		cmd.Stderr = cmd.Stdout
	} else {
		cmd.Stderr = mk(&errb, true)
	}
	finish := func() ([]byte, []byte) {
		mu.Lock()
		defer mu.Unlock()
		return append([]byte(nil), out.Bytes()...), append([]byte(nil), errb.Bytes()...)
	}
	if c == nil || !runMu.TryLock() {
		err = cmd.Run()
		stdout, stderr = finish()
		return
	}
	defer runMu.Unlock()
	p := &Printer{W: c.W, TTY: c.TTY && !c.Verbose, Now: c.Now, Green: c.Green, Reset: c.Reset, Lazy: step.Lazy, Every: c.Every, MinDone: c.MinDone}
	p.Begin(step.Label, step.Note, step.Doing, step.Unit)
	if c.Verbose {
		fmt.Fprintf(c.W, "    $ %s\n", Command(cmd))
	}
	done := make(chan struct{})
	var wg sync.WaitGroup
	if !c.Verbose {
		iv := c.Interval
		if iv <= 0 {
			iv = time.Second
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			t := time.NewTicker(iv)
			defer t.Stop()
			for {
				select {
				case <-done:
					return
				case <-t.C:
					p.Tick(int(n.Load()))
				}
			}
		}()
	}
	err = cmd.Run()
	close(done)
	wg.Wait()
	p.End(err == nil, int(n.Load()))
	stdout, stderr = finish()
	return
}

type lockedWriter struct {
	mu *sync.Mutex
	w  io.Writer
}

func (l *lockedWriter) Write(b []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.w.Write(b)
}

// lineSink counts the lines for which count returns true.
type lineSink struct {
	count func(string) bool
	n     *atomic.Int64
	mu    sync.Mutex
	part  []byte
}

func (s *lineSink) Write(b []byte) (int, error) {
	if s.count == nil {
		return len(b), nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.part = append(s.part, b...)
	for {
		i := bytes.IndexByte(s.part, '\n')
		if i < 0 {
			break
		}
		if s.count(strings.TrimRight(string(s.part[:i]), "\r")) {
			s.n.Add(1)
		}
		s.part = s.part[i+1:]
	}
	return len(b), nil
}

// prefixWriter indents each line it forwards.
type prefixWriter struct {
	w      io.Writer
	prefix string
	part   []byte
}

func (p *prefixWriter) Write(b []byte) (int, error) {
	p.part = append(p.part, b...)
	for {
		i := bytes.IndexByte(p.part, '\n')
		if i < 0 {
			break
		}
		fmt.Fprintf(p.w, "%s%s\n", p.prefix, strings.TrimRight(string(p.part[:i]), "\r"))
		p.part = p.part[i+1:]
	}
	return len(b), nil
}
