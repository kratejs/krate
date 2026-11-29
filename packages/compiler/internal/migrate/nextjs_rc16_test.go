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
	if len(manual) != 0 {
		t.Errorf("a wrapper passing its src prop on resolves per call site, nothing to report: %q", manual)
	}
	for _, c := range []struct {
		src     string
		dynamic bool
	}{
		{"function Img(props) { return <NextImage src={props.src} alt='' /> }", false},
		{"const Img = (p: ImageProps) => <NextImage src={p.src} alt='' />", false},
		{"export function Avatar({ user }) { return <NextImage src={user.avatar} alt='' /> }", true},
		{"export function Shot() { const [s] = useState('/a.png'); return <NextImage src={s} alt='' /> }", true},
	} {
		_, _, manual = rewriteNextGlobalImports("import NextImage from 'next/image'\n" + c.src + "\n")
		if got := len(manual) == 1 && strings.Contains(manual[0], "KR8803"); got != c.dynamic {
			t.Errorf("%s: reported=%v, want %v (%q)", c.src, got, c.dynamic, manual)
		}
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
	if hasManualReason(rep, "components/Image.tsx", "KR8803") {
		t.Errorf("a src prop passed through is resolved per call site, not a manual item: %+v", rep.Manual)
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

func TestImageSizesIsReported(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"next.config.js": "module.exports = { images: { deviceSizes: [640, 1080], imageSizes: [16, 32], minimumCacheTTL: 60 } };\n",
		"app/page.tsx":   `export default function P() { return <main/>; }`,
	})
	if !hasWarning(rep, "images.imageSizes was not translated") || !hasWarning(rep, "images.minimumCacheTTL has no Krate equivalent") {
		t.Errorf("left-out image keys not listed: %q", rep.Warnings)
	}
}

func TestBarePublicEnvPrefixIsNotAVariable(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"app/page.tsx": "// reads process.env.NEXT_PUBLIC_* at build time\nexport default function P() { return <main>{process.env.NEXT_PUBLIC_SITE}</main>; }\n",
	})
	for _, line := range rep.Info {
		if strings.Contains(line, "public env vars") && strings.Contains(line, "NEXT_PUBLIC_,") || strings.HasSuffix(line, " NEXT_PUBLIC_") {
			t.Errorf("bare prefix listed: %q", line)
		}
	}
	if !hasInfo(rep, "NEXT_PUBLIC_SITE") {
		t.Errorf("real variable not listed: %q", rep.Info)
	}
}

func TestRootScriptPathsIntoTheAppTreeFollowTheMove(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"app/page.tsx":           "import tags from './tag-data.json';\nexport default function P() { return <main>{Object.keys(tags).length}</main>; }\n",
		"app/tag-data.json":      `{"a":1}`,
		"app/layout.tsx":         "export default function L({ children }) { return <html><body>{children}</body></html>; }\n",
		"contentlayer.config.ts": "import { writeFileSync } from 'fs';\nexport function onSuccess() {\n  writeFileSync('./app/tag-data.json', '{}');\n  writeFileSync('app/search.json', '[]');\n}\n",
	})
	f := findPlan(rep, "contentlayer.config.ts")
	if f == nil {
		t.Fatalf("contentlayer.config.ts not planned: %+v", rep.Manual)
	}
	asset := ""
	for _, p := range rep.Files {
		if p.Source == "app/tag-data.json" {
			asset = p.Target
		}
	}
	if asset == "" || !strings.Contains(string(f.Content), "writeFileSync('./"+asset+"'") {
		t.Errorf("path not repointed at %q:\n%s", asset, f.Content)
	}
	if !hasManualReason(rep, "contentlayer.config.ts", `"app/search.json"`) {
		t.Errorf("unplanned path into the moved tree not reported: %+v", rep.Manual)
	}
}

func TestCatchAllParamJoinIsDropped(t *testing.T) {
	out, rewrites, manual := rewriteCatchAllParams("export default async function P({ params }) {\n  const slug = decodeURI((await params).slug.join('/'));\n  return <p>{slug}</p>;\n}\n", "src/pages/blog/[...slug].tsx")
	if !strings.Contains(out, "decodeURI((await params).slug)") || len(rewrites) != 1 || len(manual) != 0 {
		t.Errorf("join not dropped: %q %q\n%s", rewrites, manual, out)
	}
	_, _, manual = rewriteCatchAllParams("export default function P({ params }) { return <p>{params.parts.map((p) => p).length}{params.parts[0]}</p>; }\n", "src/pages/[[...parts]].tsx")
	if len(manual) != 1 || !strings.Contains(manual[0], "parts.split(\"/\")") {
		t.Errorf("array use not reported: %q", manual)
	}
	_, _, manual = rewriteCatchAllParams("export default function P({ params }) { return <p>{params.id.length}</p>; }\n", "src/pages/[id].tsx")
	if len(manual) != 0 {
		t.Errorf("a plain param was reported: %q", manual)
	}
}

func TestNextRouterUsesTheGeneratedHelper(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"pages/index.tsx": "import Router, { useRouter, type NextRouter } from 'next/router';\nimport ErrorPage from 'next/error';\nexport default function Home() {\n  const router: NextRouter = useRouter();\n  if (!router.query.id) return <ErrorPage statusCode={404} />;\n  return <button onClick={() => Router.push('/about')}>{router.asPath}</button>;\n}\n",
		"pages/about.tsx": "import { withRouter, SingletonRouter } from \"next/router\";\nfunction About({ router }) { return <p>{router.pathname}</p>; }\nexport default withRouter(About);\n",
		"pages/ns/a.tsx":  "import * as R from 'next/router';\nexport default function A() { return <p>{R.default.asPath}</p>; }\n",
	})
	home := findPlan(rep, "src/pages/index.tsx")
	if home == nil {
		t.Fatalf("index not planned: %+v", rep.Files)
	}
	body := string(home.Content)
	for _, want := range []string{
		"import { Router, useRouter } from '../migrated/next-router';",
		"import type { NextRouter } from '../migrated/next-router';",
		"import ErrorPage from '../migrated/next-error';",
	} {
		if !strings.Contains(body, want) {
			t.Errorf("index lacks %q:\n%s", want, body)
		}
	}
	if strings.Contains(body, "next/") {
		t.Errorf("next import left:\n%s", body)
	}
	if h := findPlan(rep, nextRouterHelper); h == nil || !strings.Contains(string(h.Content), "export function useRouter()") {
		t.Errorf("router helper not planned: %+v", h)
	}
	if findPlan(rep, nextErrorHelper) == nil {
		t.Error("error helper not planned")
	}
	about := findPlan(rep, "src/pages/about.tsx")
	if about == nil || !strings.Contains(string(about.Content), `import { withRouter } from "../migrated/next-router";`) || !strings.Contains(string(about.Content), `import { SingletonRouter } from "next/router";`) {
		t.Errorf("about not rewritten: %s", about.Content)
	}
	if !hasManualReason(rep, "pages/about.tsx", "SingletonRouter from next/router has no Krate equivalent") || !hasManualReason(rep, "pages/about.tsx", "withRouter") {
		t.Errorf("about manual items missing: %+v", rep.Manual)
	}
	if !hasManualReason(rep, "pages/ns/a.tsx", "namespace") {
		t.Errorf("namespace import not reported: %+v", rep.Manual)
	}
}

func TestPagesAppBecomesTheRootLayout(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"pages/_app.tsx":       "import type { AppProps } from 'next/app';\nimport { useEffect } from 'react';\nimport '../styles/global.css';\nimport { Shell } from '../components/shell';\n\nexport default function App({ Component, pageProps }: AppProps) {\n  useEffect(() => { document.body.classList.remove('loading'); }, []);\n  return (\n    <Shell>\n      <main>\n        <Component {...pageProps} />\n      </main>\n    </Shell>\n  );\n}\n",
		"pages/index.tsx":      "export default function Home() { return <h1>Home</h1>; }\n",
		"styles/global.css":    "body { margin: 0 }\n",
		"components/shell.tsx": "export function Shell({ children }) { return <div>{children}</div>; }\n",
	})
	f := findPlan(rep, "src/pages/_layout.tsx")
	if f == nil || f.Kind != KindLayout {
		t.Fatalf("layout not planned: %+v", rep.Files)
	}
	body := string(f.Content)
	for _, want := range []string{"export default function App({ children }: { children?: any })", "<main>\n        {children}\n      </main>", "useEffect(", "'../../styles/global.css'"} {
		if !strings.Contains(body, want) {
			t.Errorf("layout lacks %q:\n%s", want, body)
		}
	}
	if strings.Contains(body, "next/app") || strings.Contains(body, "Component") {
		t.Errorf("Next _app parts left:\n%s", body)
	}
	for _, m := range rep.Manual {
		if m.Source == "pages/_app.tsx" {
			t.Errorf("unexpected manual item: %+v", m)
		}
	}

	out, notes, reason := pagesAppToLayout("const MyApp = ({ Component, pageProps, router }) => <Providers><Component {...pageProps} /></Providers>;\nexport default MyApp;\n")
	if reason != "" || !strings.Contains(out, "({ children }: { children?: any }) => <Providers>{children}</Providers>") || len(notes) != 1 || !strings.Contains(notes[0], "router") {
		t.Errorf("arrow _app: %q %q\n%s", reason, notes, out)
	}
	out, _, reason = pagesAppToLayout("function MyApp(props: AppProps) {\n  const { Component, pageProps } = props;\n  return <Component {...pageProps} />;\n}\nexport default MyApp;\n")
	if reason != "" || !strings.Contains(out, "return <>{children}</>;") || strings.Contains(out, "props;") {
		t.Errorf("props _app: %q\n%s", reason, out)
	}
	_, _, reason = pagesAppToLayout("export default function App({ Component, pageProps }) {\n  const getLayout = Component.getLayout ?? ((p) => p);\n  return getLayout(<Component {...pageProps} />);\n}\n")
	if reason == "" {
		t.Error("getLayout must not be translated")
	}
}

func TestUntranslatablePagesAppIsReported(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"pages/_app.tsx":  "import App from 'next/app';\nexport default class MyApp extends App { render() { const { Component, pageProps } = this.props; return <Component {...pageProps} />; } }\n",
		"pages/index.tsx": "export default function Home() { return <h1>Home</h1>; }\n",
	})
	if findPlan(rep, "src/pages/_layout.tsx") != nil {
		t.Error("a layout was generated for a class _app")
	}
	if !hasManualReason(rep, "pages/_app.tsx", "not turned into a layout") {
		t.Errorf("class _app not reported: %+v", rep.Manual)
	}
	if anyManualReason(rep, "has no copied target") {
		t.Errorf("false relative import item: %+v", rep.Manual)
	}
}

func TestUseClientLayoutWithPackagesIsSplit(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"app/layout.tsx":       "export default function L({ children }) { return <html><body>{children}</body></html>; }\n",
		"app/dash/layout.tsx":  "'use client';\nimport { useState } from 'react';\nimport { Menu } from 'lucide-react';\nimport { Nav } from './nav';\nexport default function DashLayout({ children }: { children: React.ReactNode }) {\n  const [open, setOpen] = useState(false);\n  return <div><button onClick={() => setOpen(!open)}><Menu className={open ? 'a' : 'b'} /></button><Nav />{children}</div>;\n}\n",
		"app/dash/nav.tsx":     "export function Nav() { return <nav/>; }\n",
		"app/dash/page.tsx":    "export default function P() { return <h1>dash</h1>; }\n",
		"app/plain/layout.tsx": "'use client';\nimport { useState } from 'react';\nexport default function L({ children }) { const [n] = useState(0); return <div>{n}{children}</div>; }\n",
		"app/plain/page.tsx":   "export default function P() { return <h1>plain</h1>; }\n",
	})
	layout := findPlan(rep, "src/pages/dash/_layout.tsx")
	shell := findPlan(rep, "src/migrated/app/dash/layout.tsx")
	if layout == nil || shell == nil {
		t.Fatalf("split not planned: %+v", rep.Files)
	}
	if !strings.Contains(string(layout.Content), `import ClientLayout from "../../migrated/app/dash/layout";`) || !strings.Contains(string(layout.Content), "export default async function Layout") {
		t.Errorf("wrapper layout:\n%s", layout.Content)
	}
	if !strings.HasPrefix(string(shell.Content), "'use client';") || !strings.Contains(string(shell.Content), "from './nav'") {
		t.Errorf("shell:\n%s", shell.Content)
	}
	if p := findPlan(rep, "src/pages/plain/_layout.tsx"); p == nil || !strings.HasPrefix(string(p.Content), "'use client'") {
		t.Errorf("a client layout without packages must stay as written: %+v", p)
	}
}

func TestNextIntlSetupIsReported(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":                `{"dependencies":{"next":"16.0.0","next-intl":"4.0.0"}}`,
		"next.config.ts":              "import createNextIntlPlugin from 'next-intl/plugin';\nconst withNextIntl = createNextIntlPlugin();\nexport default withNextIntl({});\n",
		"src/i18n/request.ts":         "import * as rootParams from 'next/root-params';\nimport { getRequestConfig } from 'next-intl/server';\nexport default getRequestConfig(async () => ({ locale: await rootParams.locale(), messages: {} }));\n",
		"src/app/[locale]/layout.tsx": "import { NextIntlClientProvider } from 'next-intl';\nimport { getLocale } from 'next-intl/server';\nexport default async function L({ children }) { const l = await getLocale(); return <html lang={l}><body><NextIntlClientProvider>{children}</NextIntlClientProvider></body></html>; }\n",
		"src/app/[locale]/page.tsx":   "import { getTranslations } from 'next-intl/server';\nexport default async function P() { const t = await getTranslations('home'); return <h1>{t('title')}</h1>; }\n",
		"src/proxy.ts":                "import createMiddleware from 'next-intl/middleware';\nexport default createMiddleware({ locales: ['en'], defaultLocale: 'en' });\nexport const config = { matcher: '/((?!api|_next|.*\\\\..*).*)' };\n",
	})
	for source, want := range map[string]string{
		"next.config.ts":              "createNextIntlPlugin",
		"src/i18n/request.ts":         "getRequestConfig",
		"src/app/[locale]/layout.tsx": "without locale and messages",
		"src/app/[locale]/page.tsx":   "getTranslations from next-intl/server",
		"src/proxy.ts":                "next-intl/middleware",
	} {
		if !hasManualReason(rep, source, want) {
			t.Errorf("%s: no manual item with %q: %+v", source, want, rep.Manual)
		}
	}
	if !hasManualReason(rep, "src/i18n/request.ts", "next/root-params") {
		t.Errorf("next/root-params not reported: %+v", rep.Manual)
	}
	if anyManualReason(rep, "not a static array") {
		t.Errorf("string matcher reported: %+v", rep.Manual)
	}
}
