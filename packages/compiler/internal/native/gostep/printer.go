// Package gostep reports progress for the slow, silent Go steps of a native
// build: downloading the Go toolchain, downloading modules and compiling the
// Go host. On a terminal a step shows a live elapsed timer; when output is
// piped (pnpm on Windows, CI) it prints plain lines with no ANSI sequences.
package gostep

import (
	"fmt"
	"io"
	"strings"
	"time"
)

// Printer renders one step at a time. It is not safe for concurrent use;
// Run serializes access.
type Printer struct {
	W       io.Writer
	TTY     bool
	Now     func() time.Time
	Green   string // style for the phase marker, "" for none
	Reset   string
	Every   time.Duration // plain-mode interval between "still ..." lines
	MinDone time.Duration // shortest step that gets a "done" line
	// Lazy holds back the phase line until the step has run for LazyAfter,
	// so a warm machine prints nothing for a step that finishes at once.
	Lazy      bool
	LazyAfter time.Duration

	label, doing, unit string
	start, lastPlain   time.Time
	drawn, announced   bool
	note               string
}

// FormatDuration renders d as "47s" or "2m05s".
func FormatDuration(d time.Duration) string {
	s := int(d.Round(time.Second) / time.Second)
	if s < 60 {
		return fmt.Sprintf("%ds", s)
	}
	return fmt.Sprintf("%dm%02ds", s/60, s%60)
}

func (p *Printer) now() time.Time {
	if p.Now != nil {
		return p.Now()
	}
	return time.Now()
}

func (p *Printer) every() time.Duration {
	if p.Every > 0 {
		return p.Every
	}
	return 15 * time.Second
}

func (p *Printer) minDone() time.Duration {
	if p.MinDone > 0 {
		return p.MinDone
	}
	return 3 * time.Second
}

func countText(n int, unit string) string {
	if n <= 0 || unit == "" {
		return ""
	}
	return fmt.Sprintf("%d %s", n, unit)
}

// Begin prints the phase line. doing is the verb phrase used by the later
// "still ..." lines, for example "compiling the Go host".
func (p *Printer) Begin(label, note, doing, unit string) {
	p.label, p.doing, p.unit = label, doing, unit
	p.start = p.now()
	p.lastPlain = p.start
	p.drawn, p.announced, p.note = false, false, note
	if !p.Lazy {
		p.announce()
	}
}

func (p *Printer) announce() {
	p.announced = true
	line := p.label
	if p.note != "" {
		line += " (" + p.note + ")"
	}
	fmt.Fprintf(p.W, "  %s>%s %s\n", p.Green, p.Reset, line)
}

// Tick refreshes the live display; count is the number of units done so far.
func (p *Printer) Tick(count int) {
	now := p.now()
	el := now.Sub(p.start)
	c := countText(count, p.unit)
	if !p.announced {
		after := p.LazyAfter
		if after <= 0 {
			after = 2 * time.Second
		}
		if el < after {
			return
		}
		p.announce()
		p.lastPlain = now
	}
	if p.TTY {
		if el < time.Second {
			return
		}
		text := "    " + FormatDuration(el)
		if c != "" {
			text += "  " + c
		}
		fmt.Fprintf(p.W, "\r%s\x1b[K", text)
		p.drawn = true
		return
	}
	if now.Sub(p.lastPlain) < p.every() {
		return
	}
	p.lastPlain = now
	line := "    still " + p.doing + ", " + FormatDuration(el)
	if c != "" {
		line += " (" + c + " so far)"
	}
	fmt.Fprintln(p.W, line)
}

// End closes the step. A successful step that took a while prints a summary
// line; the live line is cleared on a terminal either way.
func (p *Printer) End(ok bool, count int) {
	if p.TTY && p.drawn {
		fmt.Fprint(p.W, "\r\x1b[K")
	}
	p.drawn = false
	el := p.now().Sub(p.start)
	if !p.announced || !ok || el < p.minDone() {
		return
	}
	line := "    done in " + FormatDuration(el)
	if c := countText(count, p.unit); c != "" {
		line += " (" + c + ")"
	}
	fmt.Fprintln(p.W, strings.TrimRight(line, " "))
}
