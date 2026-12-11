package build

import (
	"strings"
	"testing"
)

// TestPropReachesTwoWrapperComponents: a page passes a prop to a component
// whose child chain is two app wrappers, the outer one forwarding its rest
// props from a branch. The prop stays bound to the component that owns it.
func TestPropReachesTwoWrapperComponents(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"src/components/Card.tsx": `import Anchor from './Anchor'
import Pic from './Pic'
const Card = ({ title, href }) => (
  <Anchor href={href}>
    <Pic alt={title} />
  </Anchor>
)
export default Card
`,
		"src/components/Anchor.tsx": `const Anchor = ({ href, ...rest }) => {
  if (href && href.startsWith('/')) {
    return <a className="x" href={href} {...rest} />
  }
  return <a className="x" target="_blank" href={href} {...rest} />
}
export default Anchor
`,
		"src/components/Pic.tsx": "const Pic = ({ src, ...rest }) => <img src={`${src || ''}/a.png`} {...rest} />\nexport default Pic\n",
		"src/pages/index.tsx": `import Card from '../components/Card'
export default function Page() {
  return <Card title="hello" href="/x" />
}
`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("build failed: %v\n%s", err, logs())
	}
	html := readDistPage(t, root, "index.html")
	if !strings.Contains(html, `alt=hello`) || !strings.Contains(html, `href=/x`) {
		t.Errorf("the prop should reach the nested wrapper:\n%s", html)
	}
}
