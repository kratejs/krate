package migrate

import (
	"strings"
	"testing"
)

func scanGaps(t *testing.T, files map[string]string) *Report {
	t.Helper()
	rep, err := ScanNextWithOptions(gapsProject(t, files), ScanOptions{})
	if err != nil {
		t.Fatal(err)
	}
	return rep
}

func anyManualReason(rep *Report, contains string) bool {
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, contains) {
			return true
		}
	}
	return false
}

func TestAuthTypeImportGoesBelowUseClient(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":           `{"dependencies":{"next":"16.0.0","next-auth":"5.0.0-beta.32"}}`,
		"tsconfig.json":          `{"compilerOptions":{"paths":{"@/*":["./src/*"]}}}`,
		"src/auth.ts":            "import NextAuth from 'next-auth';\nimport GitHub from 'next-auth/providers/github';\nexport const { handlers, auth } = NextAuth({ providers: [GitHub] });\n",
		"src/app/page.tsx":       "import { auth } from '@/auth';\nimport { Who } from '@/components/who';\nexport default async function P() { return <Who session={await auth()} />; }\n",
		"src/components/who.tsx": "// shows the user\n\"use client\";\n\nimport type { Session } from \"next-auth\";\nimport { useState } from \"react\";\nexport const Who = ({ session }: { session: Session | null }) => { const [n] = useState(0); return <b>{n}</b>; };\n",
	})
	f := findPlan(rep, "src/components/who.tsx")
	if f == nil {
		t.Fatalf("who.tsx not planned: %+v", rep.Files)
	}
	body := string(f.Content)
	if !strings.HasPrefix(body, "// shows the user\n\"use client\";\n") || !strings.Contains(body, "import type { Session } from \"@krate/auth\";") {
		t.Errorf("the @krate/auth type import must follow the directive:\n%s", body)
	}
}

func TestInsertImportAfterDirective(t *testing.T) {
	for _, c := range []struct{ src, want string }{
		{"\"use client\";\nx();\n", "\"use client\";\nI\nx();\n"},
		{"/* c */\n'use server'\n\nx();\n", "/* c */\n'use server'\nI\n\nx();\n"},
		{"#!/usr/bin/env node\n\"use strict\";\nx();\n", "#!/usr/bin/env node\n\"use strict\";\nI\nx();\n"},
		{"#!/usr/bin/env node\nx();\n", "#!/usr/bin/env node\nI\nx();\n"},
		{"x();\n", "I\nx();\n"},
	} {
		if got := insertImportAfterDirective(c.src, "I\n"); got != c.want {
			t.Errorf("insertImportAfterDirective(%q) = %q, want %q", c.src, got, c.want)
		}
	}
}

func TestNextImageDefaultAndNamedImports(t *testing.T) {
	src := "import NextImage, { ImageProps } from 'next/image'\nconst Image = ({ src, ...rest }: ImageProps) => <NextImage src={src} {...rest} />\nexport default Image\n"
	out, rewrites, manual := rewriteNextGlobalImports(src)
	for _, want := range []string{`import { Image as NextImage } from '@krate/runtime';`, `import type { ImageProps } from '@krate/runtime';`} {
		if !strings.Contains(out, want) {
			t.Errorf("output lacks %q:\n%s", want, out)
		}
	}
	if strings.Contains(out, "next/image") || len(rewrites) == 0 {
		t.Errorf("next/image import left in place:\n%s", out)
	}
	if len(manual) != 1 || !strings.Contains(manual[0], "KR8803") {
		t.Errorf("a run-time src must be reported: %q", manual)
	}

	out, _, manual = rewriteNextGlobalImports("import Image from \"next/image\";\nimport Link, { type LinkProps } from \"next/link\";\nimport { StaticImageData } from \"next/image\";\nconst hero = \"/hero.png\";\nexport const A = (p: LinkProps) => <Link {...p}><Image src={hero} alt=\"\" /><Image src=\"/b.png\" alt=\"\" /></Link>;\n")
	if strings.Contains(out, "import Image") || strings.Contains(out, "import Link") || !strings.Contains(out, `import type { LinkProps } from "@krate/runtime";`) {
		t.Errorf("globals not rewritten:\n%s", out)
	}
	if !strings.Contains(out, `import { StaticImageData } from "next/image";`) || len(manual) != 1 || !strings.Contains(manual[0], "StaticImageData") {
		t.Errorf("StaticImageData must stay and be reported: %q\n%s", manual, out)
	}
}

func TestNextHeadersIsNotNextHead(t *testing.T) {
	_, rewrites, manual := rewriteNextSource("import { cookies } from 'next/headers';\nexport default async function P() { return <p>{(await cookies()).get('a')?.value}</p>; }\n", KindPage)
	for _, r := range append(rewrites, manual...) {
		if strings.Contains(r, "next/head") {
			t.Errorf("next/headers reported as next/head: %q", r)
		}
	}
}

func TestSharedNextImageWrapperIsRewritten(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"tsconfig.json":        `{"compilerOptions":{"paths":{"@/*":["./*"]}}}`,
		"components/Image.tsx": "import NextImage, { ImageProps } from 'next/image'\nconst Image = ({ src, ...rest }: ImageProps) => <NextImage src={src} {...rest} />\nexport default Image\n",
		"app/layout.tsx":       "export default function L({ children }) { return <html><body>{children}</body></html>; }\n",
		"app/page.tsx":         "import Image from '@/components/Image'\nexport default function P() { return <Image src=\"/a.png\" alt=\"\" />; }\n",
	})
	f := findPlan(rep, "components/Image.tsx")
	if f == nil || strings.Contains(string(f.Content), "next/image") {
		t.Fatalf("components/Image.tsx not rewritten: %+v", f)
	}
	if !hasManualReason(rep, "components/Image.tsx", "KR8803") {
		t.Errorf("run-time src not reported: %+v", rep.Manual)
	}
}

func TestNextScriptsBehindEnvPrefixes(t *testing.T) {
	scripts := map[string]any{
		"dev":   "cross-env INIT_CWD=$PWD next dev",
		"build": "cross-env NODE_OPTIONS='--max-old-space-size=4096' next build && node ./scripts/postbuild.mjs",
		"b2":    "dotenv -e .env.local -- next build",
		"start": "NODE_ENV=production next start -p 4000",
		"bare":  "next",
		"flags": "next --turbo -p 3001",
		"seq":   "rimraf .next; next build",
		"lint":  "next lint",
		"other": "node next.js",
	}
	rep := &Report{}
	var rewrites []string
	stays := rewriteNextScripts(scripts, nodeDeploy{}, rep, &rewrites)
	for name, want := range map[string]string{
		"dev":   "cross-env INIT_CWD=$PWD krate dev",
		"build": "cross-env NODE_OPTIONS='--max-old-space-size=4096' krate build && node ./scripts/postbuild.mjs",
		"b2":    "dotenv -e .env.local -- krate build",
		"start": "NODE_ENV=production krate start --port 4000",
		"bare":  "krate dev",
		"flags": "krate dev --port 3001",
		"seq":   "rimraf .next; krate build",
		"lint":  "next lint",
		"other": "node next.js",
	} {
		if scripts[name] != want {
			t.Errorf("scripts.%s = %q, want %q", name, scripts[name], want)
		}
	}
	if !stays {
		t.Error("next lint keeps next installed")
	}
}

func TestStringMiddlewareMatcherIsStatic(t *testing.T) {
	for _, cfg := range []string{
		"export const config = { matcher: '/((?!api|_next/static|favicon.ico).*)' };\n",
		"const m = \"/((?!api).*)\";\nexport const config = { matcher: m };\n",
	} {
		rep := scanGaps(t, map[string]string{
			"src/app/page.tsx": `export default function P() { return <main/>; }`,
			"src/proxy.ts":     "export function proxy(request: Request) { return new Response('x'); }\n" + cfg,
		})
		if anyManualReason(rep, "matcher") {
			t.Errorf("a string matcher was reported: %+v", rep.Manual)
		}
		mw := findPlan(rep, "src/middleware.ts")
		if mw == nil || !strings.Contains(string(mw.Content), "__krateMatcher") {
			t.Errorf("string matcher not translated: %+v", mw)
		}
	}
}
