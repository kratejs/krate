package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

// A section package's barrel re-exports a registry that imports every
// section. A page that renders one section links that section's stylesheet
// and the chart it renders, not every section's: a parameter of the chart
// named like the registry's export does not run the registry.
func TestBarrelRegistryKeepsOnlyRenderedSectionCSS(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	pkg := "node_modules/pagekit/"
	site := buildSharedSite(t, root, map[string]string{
		pkg + "package.json":    `{"name":"pagekit","version":"1.0.0","main":"index.ts","sideEffects":["*.css"]}`,
		pkg + "chart/chart.css": `.chart-mark{color:red}`,
		pkg + "chart/buckets.ts": `export function bucket(data: number[], sections?: number) {
  var n = sections || data.length;
  return data.slice(0, n);
}
`,
		pkg + "chart/chart.tsx": `import './chart.css';
import { bucket } from './buckets';
export function Chart(props: { data: number[]; sections?: number }) {
  return <figure class="chart-mark">{bucket(props.data, props.sections).map((d) => <i>{d}</i>)}</figure>;
}
`,
		pkg + "stats/stats.css": `.stats-mark{color:blue}`,
		pkg + "stats/stats.tsx": `import './stats.css';
import { Chart } from '../chart/chart';
export function StatsSection() { return <section class="stats-mark"><Chart data={[1, 2, 3]} sections={2} /></section>; }
`,
		pkg + "hero/hero.css": `.hero-mark{color:green}`,
		pkg + "hero/hero.tsx": `import './hero.css';
export function HeroSection() { return <section class="hero-mark">hero</section>; }
`,
		pkg + "faq/faq.css": `.faq-mark{color:pink}`,
		pkg + "faq/faq.tsx": `import './faq.css';
export function FaqSection() { return <section class="faq-mark">faq</section>; }
`,
		pkg + "registry.ts": `import { StatsSection } from './stats/stats';
import { HeroSection } from './hero/hero';
import { FaqSection } from './faq/faq';
export const sections = [
  { id: 'stats', component: StatsSection },
  { id: 'hero', component: HeroSection },
  { id: 'faq', component: FaqSection },
];
`,
		pkg + "index.ts": `export * from './chart/chart';
export * from './stats/stats';
export * from './hero/hero';
export * from './faq/faq';
export * from './registry';
`,
		"src/pages/index.tsx": `import { StatsSection } from 'pagekit';
export default function Page() { return <main><StatsSection /></main>; }
`,
	}, false)

	html := site.read(t, "index.html")
	var css strings.Builder
	for _, m := range regexp.MustCompile(`<link rel="?stylesheet"? href="?/([^" >]+\.css)`).FindAllStringSubmatch(html, -1) {
		data, err := os.ReadFile(filepath.Join(site.cfg.OutDir, filepath.FromSlash(m[1])))
		if err != nil {
			t.Fatal(err)
		}
		css.Write(data)
	}
	for _, want := range []string{".stats-mark", ".chart-mark"} {
		if !strings.Contains(css.String(), want) {
			t.Errorf("page CSS lacks %s:\n%s", want, css.String())
		}
	}
	for _, unused := range []string{".hero-mark", ".faq-mark"} {
		if strings.Contains(css.String(), unused) {
			t.Errorf("page CSS holds %s of a section it does not render:\n%s", unused, css.String())
		}
	}
}
