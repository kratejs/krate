package migrate

import (
	"strings"
	"testing"
)

// A made-up metrics table in the shape of next's capsize-font-metrics.json.
const fakeFontMetrics = `{
  "arial": {"category": "sans-serif", "ascent": 1800, "descent": -400, "lineGap": 0, "unitsPerEm": 2000, "xWidthAvg": 800},
  "timesNewRoman": {"category": "serif", "ascent": 900, "descent": -200, "lineGap": 0, "unitsPerEm": 1000, "xWidthAvg": 500},
  "inter": {"category": "sans-serif", "ascent": 2000, "descent": -500, "lineGap": 0, "unitsPerEm": 2000, "xWidthAvg": 1000},
  "notoSerif": {"category": "serif", "ascent": 1000, "descent": -250, "lineGap": 100, "unitsPerEm": 1000, "xWidthAvg": 400}
}`

const fontMetricsLayout = `import { Inter, Noto_Serif } from "next/font/google";
const inter = Inter({ subsets: ["latin"] });
const serif = Noto_Serif({ subsets: ["latin"], variable: "--font-serif" });
export default function RootLayout({ children }: { children: any }) {
  return <html><body className={inter.className + " " + serif.variable}>{children}</body></html>;
}
`

func TestFontMetricsKeyFollowsNext(t *testing.T) {
	for family, want := range map[string]string{"Inter": "inter", "Noto Serif": "notoSerif", "IBM Plex Sans": "iBMPlexSans", "Roboto Mono": "robotoMono"} {
		if got := fontMetricsKey(family); got != want {
			t.Errorf("fontMetricsKey(%q) = %q, want %q", family, got, want)
		}
	}
}

// With next's metrics in the project, a Google font gets the metric-adjusted
// fallback face next/font writes, first in its font stack. Nothing is fetched.
func TestNextFontGoogleFallbackFaceFromProjectMetrics(t *testing.T) {
	root := gapsProject(t, map[string]string{
		"app/page.tsx":   `export default function Page() { return <p>hi</p>; }`,
		"app/layout.tsx": fontMetricsLayout,
		"node_modules/next/dist/server/capsize-font-metrics.json": fakeFontMetrics,
	})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	css := fontCSS(t, rep)
	for _, want := range []string{
		// Inter: size-adjust (1000/2000)/(800/2000) = 125%; ascent 2000/(2000*1.25) = 80%.
		"@font-face {\n  font-family: \"Inter Fallback\";\n  src: local(\"Arial\");\n  ascent-override: 80.00%;\n  descent-override: 20.00%;\n  line-gap-override: 0.00%;\n  size-adjust: 125.00%;\n}",
		// A serif family falls back to Times New Roman: (400/1000)/(500/1000) = 80%.
		"font-family: \"Noto Serif Fallback\";\n  src: local(\"Times New Roman\");\n  ascent-override: 125.00%;\n  descent-override: 31.25%;\n  line-gap-override: 12.50%;\n  size-adjust: 80.00%;",
		`.krate-font-inter { font-family: "Inter", "Inter Fallback", ui-sans-serif, system-ui, sans-serif; }`,
		`.krate-font-serif-variable { --font-serif: "Noto Serif", "Noto Serif Fallback", ui-sans-serif, system-ui, sans-serif; }`,
	} {
		if !strings.Contains(css, want) {
			t.Errorf("css lacks %q:\n%s", want, css)
		}
	}
	if i, j := strings.LastIndex(css, "@import"), strings.Index(css, "@font-face"); j >= 0 && i > j {
		t.Errorf("@import after @font-face:\n%s", css)
	}
	layout := string(findPlan(rep, "src/pages/_layout.tsx").Content)
	if !strings.Contains(layout, `\"Inter Fallback\"`) {
		t.Errorf("the style object of the font lacks the fallback face:\n%s", layout)
	}
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "fallback face") {
			t.Errorf("metrics were found, nothing to do by hand: %+v", m)
		}
	}
	cfg := string(findPlan(rep, "krate.config.ts").Content)
	if !strings.Contains(cfg, `rel=\"preconnect\" href=\"https://fonts.googleapis.com\"`) || !strings.Contains(cfg, `href=\"https://fonts.gstatic.com\" crossorigin`) {
		t.Errorf("preconnect hints for the runtime font CSS are missing:\n%s", cfg)
	}
}

func TestNextFontGoogleAdjustFontFallbackFalse(t *testing.T) {
	root := gapsProject(t, map[string]string{
		"app/page.tsx": `export default function Page() { return <p>hi</p>; }`,
		"app/layout.tsx": `import { Inter } from "next/font/google";
const inter = Inter({ subsets: ["latin"], adjustFontFallback: false });
export default function RootLayout({ children }: { children: any }) { return <html><body className={inter.className}>{children}</body></html>; }
`,
		"node_modules/next/dist/server/capsize-font-metrics.json": fakeFontMetrics,
	})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	if css := fontCSS(t, rep); strings.Contains(css, "Fallback") {
		t.Errorf("adjustFontFallback: false must not add a face:\n%s", css)
	}
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "fallback face") {
			t.Errorf("the app turned the face off: %+v", m)
		}
	}
}

// Without next's metrics the face cannot be computed (and is not downloaded):
// a manual item names it, with the CSS to write.
func TestNextFontGoogleWithoutMetricsIsManual(t *testing.T) {
	root := gapsProject(t, map[string]string{
		"app/page.tsx":   `export default function Page() { return <p>hi</p>; }`,
		"app/layout.tsx": fontMetricsLayout,
	})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	if css := fontCSS(t, rep); strings.Contains(css, "Fallback") {
		t.Errorf("no metrics, no face:\n%s", css)
	}
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "fallback face") {
			if !strings.Contains(m.Reason, "Inter") || !strings.Contains(m.Hint, "size-adjust") || !strings.Contains(m.Hint, "ascent-override") || !strings.Contains(m.Hint, "rel=\"preload\"") {
				t.Errorf("the manual item does not show the CSS to write: %+v", m)
			}
			return
		}
	}
	t.Errorf("no manual item for the missing fallback face: %+v", rep.Manual)
}

// A woff2 file the migration copies into public/ is preloaded from the site
// head, as next/font does; preload: false and other formats are not.
func TestNextFontLocalWoff2IsPreloaded(t *testing.T) {
	root := gapsProject(t, map[string]string{
		"app/page.tsx": `export default function Page() { return <p>hi</p>; }`,
		"app/layout.tsx": `import localFont from "next/font/local";
const brand = localFont({ src: "./fonts/Brand.woff2", variable: "--font-brand" });
const quiet = localFont({ src: "./fonts/Quiet.woff2", preload: false });
const old = localFont({ src: "./fonts/Old.ttf" });
export default function RootLayout({ children }: { children: any }) {
  return <html><body className={brand.variable + " " + quiet.className + " " + old.className}>{children}</body></html>;
}
`,
		"app/fonts/Brand.woff2": "brand",
		"app/fonts/Quiet.woff2": "quiet",
		"app/fonts/Old.ttf":     "old",
	})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	cfg := string(findPlan(rep, "krate.config.ts").Content)
	if !strings.Contains(cfg, `<link rel=\"preload\" href=\"/migrated-fonts/Brand.woff2\" as=\"font\" type=\"font/woff2\" crossorigin>`) {
		t.Errorf("the preload of the local font is missing:\n%s", cfg)
	}
	if strings.Contains(cfg, "Quiet.woff2") || strings.Contains(cfg, "Old.ttf") {
		t.Errorf("preload: false and non-woff2 files must not be preloaded:\n%s", cfg)
	}
}

// The numbers next/font writes for Inter, from the metrics next ships (checked
// against calculateSizeAdjustValues in next/dist/server/font-utils.js).
func TestFontFallbackMatchesNextForInter(t *testing.T) {
	root := gapsProject(t, map[string]string{
		"app/page.tsx": `export default function Page() { return <p>hi</p>; }`,
		"app/layout.tsx": `import { Inter } from "next/font/google";
const inter = Inter({ subsets: ["latin"] });
export default function RootLayout({ children }: { children: any }) { return <html><body className={inter.className}>{children}</body></html>; }
`,
		"node_modules/next/dist/server/capsize-font-metrics.json": `{
  "arial": {"category": "sans-serif", "ascent": 1854, "descent": -434, "lineGap": 67, "unitsPerEm": 2048, "xWidthAvg": 913},
  "inter": {"category": "sans-serif", "ascent": 1984, "descent": -494, "lineGap": 0, "unitsPerEm": 2048, "xWidthAvg": 978}
}`,
	})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	css := fontCSS(t, rep)
	for _, want := range []string{"ascent-override: 90.44%", "descent-override: 22.52%", "line-gap-override: 0.00%", "size-adjust: 107.12%"} {
		if !strings.Contains(css, want) {
			t.Errorf("css lacks %q:\n%s", want, css)
		}
	}
}
