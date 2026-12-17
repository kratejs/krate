// Command chroma-export writes the chroma data krate-highlight embeds: the
// lexers as rule tables with Rust regex patterns (lexers.json.gz), the
// resolved token styles of every theme (styles.json.gz), and, with -golden,
// the chroma HTML and theme CSS the Rust tests compare against.
//
//	go run . -out ../../data
//	go run . -golden ../../tests/golden -corpus ../../tests/corpus
//
// The lexers are read from chroma itself (its XML lexers, and the Go-coded
// ones through their rules), with Krate's TypeScript type-argument rules and
// its krate-dark theme added exactly as the Go compiler registers them.
package main

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/alecthomas/chroma/v2"
	"github.com/alecthomas/chroma/v2/lexers"
	"github.com/alecthomas/chroma/v2/styles"
)

func main() {
	out := flag.String("out", "", "directory for lexers.json.gz and styles.json.gz")
	golden := flag.String("golden", "", "directory for golden HTML and CSS")
	corpus := flag.String("corpus", "", "directory of sample sources (with -golden)")
	flag.Parse()
	registerKrate()
	if *out != "" {
		if err := writeData(*out); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
	if *golden != "" {
		if err := writeGolden(*golden, *corpus); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
}

type lexerOut struct {
	Name        string          `json:"name"`
	Aliases     []string        `json:"aliases,omitempty"`
	Filenames   []string        `json:"filenames,omitempty"`
	Priority    float32         `json:"priority,omitempty"`
	EnsureNL    bool            `json:"ensure_nl,omitempty"`
	Frontmatter bool            `json:"frontmatter,omitempty"`
	States      []string        `json:"states"`
	Rules       [][]interface{} `json:"rules"`
}

func writeData(dir string) error {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	var all []lexerOut
	var skipped []string
	names := []string{}
	for _, l := range lexers.GlobalLexerRegistry.Lexers {
		names = append(names, l.Config().Name)
	}
	sort.Strings(names)
	for _, name := range names {
		t, err := exportLexer(name)
		if err != nil {
			skipped = append(skipped, fmt.Sprintf("%s: %v", name, err))
			continue
		}
		cfg := lexers.Get(name).Config()
		lo := lexerOut{
			Name: t.Name, Aliases: cfg.Aliases, Filenames: cfg.Filenames, Priority: cfg.Priority,
			EnsureNL: t.EnsureNL, Frontmatter: t.Frontmatter, States: t.States,
		}
		for _, rs := range t.Rules {
			list := []interface{}{}
			for _, r := range rs {
				list = append(list, []interface{}{r.Pattern, r.Emit, r.Mut})
			}
			lo.Rules = append(lo.Rules, list)
		}
		all = append(all, lo)
	}
	doc := map[string]interface{}{
		"chroma":  "v2.27.0",
		"classes": classList,
		"lexers":  all,
		"skipped": skipped,
	}
	if err := writeGz(filepath.Join(dir, "lexers.json.gz"), doc); err != nil {
		return err
	}
	st := map[string]interface{}{}
	for _, name := range styles.Names() {
		st[name] = exportStyle(styles.Get(name))
	}
	if err := writeGz(filepath.Join(dir, "styles.json.gz"), map[string]interface{}{
		"rank": rankedClasses(), "styles": st,
	}); err != nil {
		return err
	}
	fmt.Fprintf(os.Stderr, "%d lexers, %d skipped:\n  %s\n", len(all), len(skipped), strings.Join(skipped, "\n  "))
	return nil
}

func writeGz(path string, v interface{}) error {
	var raw bytes.Buffer
	enc := json.NewEncoder(&raw)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(v); err != nil {
		return err
	}
	var buf bytes.Buffer
	zw, _ := gzip.NewWriterLevel(&buf, gzip.BestCompression)
	zw.Header.ModTime = zw.Header.ModTime.UTC().Truncate(0)
	if _, err := zw.Write(raw.Bytes()); err != nil {
		return err
	}
	if err := zw.Close(); err != nil {
		return err
	}
	return os.WriteFile(path, buf.Bytes(), 0o644)
}

// The classes the HTML formatter writes: index into classList.
var classList, classIndex = func() ([]string, map[string]int) {
	set := map[string]bool{}
	for _, c := range chroma.StandardTypes {
		set[c] = true
	}
	var list []string
	for c := range set {
		list = append(list, c)
	}
	sort.Strings(list)
	idx := map[string]int{}
	for i, c := range list {
		idx[c] = i
	}
	return list, idx
}()

// rankedClasses lists the styled classes in chroma's token type order (the
// order ThemeCSS writes rules in).
func rankedClasses() []string {
	rank := map[string]int{}
	for tt, class := range chroma.StandardTypes {
		if r, ok := rank[class]; !ok || int(tt) < r {
			rank[class] = int(tt)
		}
	}
	var out []string
	for c := range rank {
		out = append(out, c)
	}
	sort.Slice(out, func(i, j int) bool {
		if rank[out[i]] != rank[out[j]] {
			return rank[out[i]] < rank[out[j]]
		}
		return out[i] < out[j]
	})
	return out
}

func exportStyle(s *chroma.Style) map[string]interface{} {
	bg, fg := baseColors(s)
	entries := classEntries(s)
	cls := map[string][]interface{}{}
	for c, e := range entries {
		cls[c] = []interface{}{e.color, e.bg, e.bold, e.italic, e.underline}
	}
	return map[string]interface{}{"bg": bg, "fg": fg, "classes": cls}
}
