package build

import (
	"strings"
	"testing"
)

// TestRestSpreadForwardsDynamicChildren checks that children reach an element
// through a rest spread in components rendered at build time: a text child
// read from the caller's params, one forwarded through two wrappers, and none
// when the wrapper takes `children` out of the rest object.
func TestRestSpreadForwardsDynamicChildren(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"src/components/anchor.tsx": `export default function Anchor({ href, ...rest }: any) { return <a href={href} {...rest} />; }`,
		"src/components/wrap.tsx": `import Anchor from './anchor';
export default function Wrap({ href, ...rest }: any) { return <Anchor href={href} {...rest} />; }
export function NoKids({ children, ...rest }: any) { return <a {...rest} />; }`,
		"src/components/card.tsx": `import Anchor from './anchor';
import Wrap, { NoKids } from './wrap';
export default function Card({ title, href }: { title: string; href: string }) {
  return <h2><Anchor href={href}>{title}</Anchor><Wrap href={href + '/w'}>{title}</Wrap><NoKids href="/n">{title}</NoKids></h2>;
}`,
		"src/pages/index.tsx": `import Card from '../components/card';
import Wrap from '../components/wrap';
const rows = [{ title: 'Alpha', href: '/a' }, { title: 'Beta', href: '/b' }];
const label = 'Gamma';
export default function Home() {
  return <main>{rows.map((r) => <Card key={r.title} title={r.title} href={r.href} />)}<Wrap href="/g">{label}</Wrap><Wrap href="/t">text</Wrap></main>;
}`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logs())
	}
	html := readDistPage(t, root, "index.html")
	for _, want := range []string{
		`<a href=/a>Alpha</a>`, `<a href=/a/w>Alpha</a>`, `<a href=/b>Beta</a>`, `<a href=/b/w>Beta</a>`,
		`<a href=/n></a>`, `<a href=/g>Gamma</a>`, `<a href=/t>text</a>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
}
