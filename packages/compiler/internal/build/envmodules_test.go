package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// Environment reads in imported modules render at build time: public values
// are inlined in .js modules as in .ts ones, NODE_ENV is the build mode, and a
// variable without a public prefix reads as undefined (KR8310) instead of
// failing the render.
func TestEnvReadsInImportedModules(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/lib/env.js": `export const env = { key: process.env.KRATE_PUBLIC_KEY };
`,
		"data/site.js": `const site = {
  title: "Shell",
  logo: ` + "`${process.env.SECRET_PATH || ''}/logo.png`" + `,
};
module.exports = site;
`,
		"lib/banner.js": `import { jsx, Fragment } from "react/jsx-runtime";
var isProduction = process.env.NODE_ENV === "production";
export var Banner = ({ config }) => {
  return /* @__PURE__ */ jsx(Fragment, { children: isProduction && config.on && /* @__PURE__ */ jsx("span", { id: "banner", children: "prod" }) });
};
`,
		"src/components/Logo.tsx": `const Logo = ({ src }: { src: string }) => <img id="logo" src={src} />
export default Logo
`,
		"src/pages/index.tsx": `import { env } from "../lib/env.js";
import site from "../../data/site";
import Logo from "../components/Logo";
import { Banner } from "../../lib/banner.js";
export default function Page() {
  return <main><p id="key">{env.key}</p><h1>{site.title}</h1><Logo src={site.logo} /><Banner config={{ on: true }} /></main>;
}
`,
	}
	b, root := scProject(t, files)
	// The values of the project's .env files.
	b.Env = map[string]string{"KRATE_PUBLIC_KEY": "pk_public", "SECRET_PATH": "/secret"}
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	html := builtPageHTML(t, filepath.Join(root, "dist"), "")
	for _, want := range []string{"pk_public", "<h1>Shell</h1>", `src=/logo.png`, `<span id=banner>prod</span>`} {
		if !strings.Contains(html, want) {
			t.Errorf("page HTML lacks %q:\n%s", want, html)
		}
	}
	if strings.Contains(html, "/secret") {
		t.Errorf("a variable without a public prefix reached static output:\n%s", html)
	}
	if !strings.Contains(out, "KR8310") || !strings.Contains(out, "process.env.SECRET_PATH") {
		t.Errorf("want a KR8310 warning for process.env.SECRET_PATH:\n%s", out)
	}
	if strings.Contains(out, "KRATE_PUBLIC_KEY is not exposed") {
		t.Errorf("a public variable read in a .js module must be inlined:\n%s", out)
	}
}

// A value the build cannot evaluate is reported in the file of the component
// that renders it, not the page.
func TestBuildTimeUnknownNamesComponentFile(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/components/Badge.tsx": `export const Badge = ({ on }: { on: boolean }) => <>{on && someGlobal && <b>x</b>}</>
`,
		"src/pages/index.tsx": `import { Badge } from "../components/Badge";
export default function Page() {
  return <main><Badge on={true} /></main>;
}
`,
	}
	b, _ := scProject(t, files)
	out, err := captureBuild(b)
	if err == nil {
		t.Fatalf("want a KR8352 build error:\n%s", out)
	}
	msg := out + "\n" + err.Error()
	if !strings.Contains(msg, "KR8352") || !strings.Contains(msg, filepath.Join("src", "components", "Badge.tsx")+":1:") {
		t.Errorf("KR8352 must name Badge.tsx:\n%s", msg)
	}
}
