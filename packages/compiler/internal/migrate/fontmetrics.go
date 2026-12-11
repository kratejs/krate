package migrate

import (
	"encoding/json"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// fontMetricsFile is the table of Google font metrics that ships in the
// `next` package; next/font reads it to build a metric-adjusted fallback face.
var fontMetricsFile = filepath.Join("node_modules", "next", "dist", "server", "capsize-font-metrics.json")

type fontMetrics struct {
	Category   string  `json:"category"`
	Ascent     float64 `json:"ascent"`
	Descent    float64 `json:"descent"`
	LineGap    float64 `json:"lineGap"`
	UnitsPerEm float64 `json:"unitsPerEm"`
	XWidthAvg  float64 `json:"xWidthAvg"`
}

// fontMetricsSource reads font metrics from the project's installed `next`
// package, or from one of its parent directories (workspaces). It never
// fetches anything: with no `next` installed there are no metrics.
type fontMetricsSource struct {
	root   string
	loaded bool
	table  map[string]json.RawMessage
}

func newFontMetricsSource(root string) *fontMetricsSource { return &fontMetricsSource{root: root} }

func (s *fontMetricsSource) load() map[string]json.RawMessage {
	if s == nil {
		return nil
	}
	if s.loaded {
		return s.table
	}
	s.loaded = true
	dir := s.root
	for i := 0; i < 5; i++ {
		if data, err := os.ReadFile(filepath.Join(dir, fontMetricsFile)); err == nil {
			var table map[string]json.RawMessage
			if json.Unmarshal(data, &table) == nil {
				s.table = table
			}
			return s.table
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			break
		}
		dir = parent
	}
	return nil
}

func (s *fontMetricsSource) get(key string) (fontMetrics, bool) {
	raw, ok := s.load()[key]
	if !ok {
		return fontMetrics{}, false
	}
	var m fontMetrics
	if json.Unmarshal(raw, &m) != nil || m.UnitsPerEm <= 0 {
		return fontMetrics{}, false
	}
	return m, true
}

var fontKeyWord = regexp.MustCompile(`^\w|[A-Z]|\b\w`)

// fontMetricsKey is the key of a family in the metrics table: next's formatName
// (the first letter lower case, every word after it capitalised, no spaces).
func fontMetricsKey(family string) string {
	i := 0
	out := fontKeyWord.ReplaceAllStringFunc(family, func(w string) string {
		i++
		if i == 1 {
			return strings.ToLower(w)
		}
		return strings.ToUpper(w)
	})
	return strings.Join(strings.Fields(out), "")
}

// fallbackFace is a local() face that stands in for a web font until it loads,
// scaled so its text takes the same space.
type fallbackFace struct {
	name, local                          string
	ascent, descent, lineGap, sizeAdjust string
}

// css is the @font-face rule, in the form next/font writes.
func (f fallbackFace) css() string {
	return fmt.Sprintf("@font-face {\n  font-family: %q;\n  src: local(%q);\n  ascent-override: %s%%;\n  descent-override: %s%%;\n  line-gap-override: %s%%;\n  size-adjust: %s%%;\n}\n",
		f.name, f.local, f.ascent, f.descent, f.lineGap, f.sizeAdjust)
}

// fallbackFor computes the fallback face of a Google font family the way
// next/font does (Arial for a sans-serif family, Times New Roman for a serif
// one). It reports false when the project has no `next` metrics or the family
// is not in them.
func (s *fontMetricsSource) fallbackFor(family string) (fallbackFace, bool) {
	m, ok := s.get(fontMetricsKey(family))
	if !ok || m.XWidthAvg <= 0 {
		return fallbackFace{}, false
	}
	local, key := "Arial", "arial"
	if m.Category == "serif" {
		local, key = "Times New Roman", "timesNewRoman"
	}
	base, ok := s.get(key)
	if !ok || base.XWidthAvg <= 0 {
		return fallbackFace{}, false
	}
	sizeAdjust := (m.XWidthAvg / m.UnitsPerEm) / (base.XWidthAvg / base.UnitsPerEm)
	pct := func(v float64) string { return fmt.Sprintf("%.2f", math.Abs(v/(m.UnitsPerEm*sizeAdjust)*100)) }
	return fallbackFace{
		name:       family + " Fallback",
		local:      local,
		ascent:     pct(m.Ascent),
		descent:    pct(m.Descent),
		lineGap:    pct(m.LineGap),
		sizeAdjust: fmt.Sprintf("%.2f", math.Abs(sizeAdjust*100)),
	}, true
}
