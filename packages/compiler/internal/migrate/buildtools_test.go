package migrate

import (
	"strings"
	"testing"
)

func TestTailwindPluginDirectiveIsReported(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":         `{"dependencies":{"next":"16.0.0"}}`,
		"src/app/globals.css":  "@import \"tailwindcss\";\n@plugin \"@tailwindcss/typography\";\n@plugin '@tailwindcss/forms';\n",
		"src/app/page.tsx":     "export default function P() { return <main /> }\n",
		"src/app/plain.css":    "body { color: red }\n",
		"node_modules/x/a.css": "@plugin \"ignored\";\n",
	})
	if !hasManualReason(rep, "src/app/globals.css", "@tailwindcss/typography, @tailwindcss/forms") {
		t.Errorf("tailwind @plugin not reported: %+v", rep.Manual)
	}
	if anyManualReason(rep, "ignored") {
		t.Errorf("node_modules scanned: %+v", rep.Manual)
	}
}

func TestContentlayerBuildStepIsReported(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":     `{"dependencies":{"next":"16.0.0","contentlayer2":"0.5.0","next-contentlayer2":"0.5.0"}}`,
		"src/app/page.tsx": "import { allPosts } from 'contentlayer/generated';\nexport default function P() { return <main>{allPosts.length}</main> }\n",
	})
	if !hasManualReason(rep, "package.json", "contentlayer generates") {
		t.Fatalf("contentlayer not reported: %+v", rep.Manual)
	}
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "contentlayer generates") && !strings.Contains(m.Hint, "contentlayer2 build") {
			t.Errorf("hint = %q", m.Hint)
		}
	}
	plain := scanGaps(t, map[string]string{
		"package.json":     `{"dependencies":{"next":"16.0.0"}}`,
		"src/app/page.tsx": "export default function P() { return <main /> }\n",
	})
	if anyManualReason(plain, "contentlayer") {
		t.Errorf("false positive: %+v", plain.Manual)
	}
}

func TestNextIntlHooksInServerModuleAreReported(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":                `{"dependencies":{"next":"16.0.0","next-intl":"4.0.0"}}`,
		"src/app/[locale]/page.tsx":   "import { useTranslations } from 'next-intl';\nexport default function P() { const t = useTranslations('home'); return <h1>{t('title')}</h1>; }\n",
		"src/components/Switcher.tsx": "'use client';\nimport { useLocale } from 'next-intl';\nexport default function S() { return <b>{useLocale()}</b>; }\n",
	})
	if !hasManualReason(rep, "src/app/[locale]/page.tsx", "useTranslations from next-intl are React hooks") {
		t.Errorf("server hook use not reported: %+v", rep.Manual)
	}
	if hasManualReason(rep, "src/components/Switcher.tsx", "React hooks") {
		t.Errorf("client module reported: %+v", rep.Manual)
	}
}

func TestTailwindV3ProjectGetsAManualItem(t *testing.T) {
	rep := scanGaps(t, map[string]string{
		"package.json":       `{"dependencies":{"next":"16.0.0"},"devDependencies":{"tailwindcss":"^3.4.1","@tailwindcss/forms":"^0.5.0"}}`,
		"tailwind.config.ts": "import type { Config } from 'tailwindcss';\nexport default { plugins: [require('@tailwindcss/forms'), require(\"@tailwindcss/line-clamp\")] } satisfies Config;\n",
		"src/app/page.tsx":   "export default function P() { return <main /> }\n",
	})
	if !hasManualReason(rep, "tailwind.config.ts", "Tailwind v3 project (tailwindcss ^3.4.1)") {
		t.Fatalf("v3 project not reported: %+v", rep.Manual)
	}
	for _, want := range []string{"currentcolor", "shadow-sm", "outline-2", "palette", "@tailwindcss/forms"} {
		if !anyManualReason(rep, want) {
			t.Errorf("manual item does not name %q: %+v", want, rep.Manual)
		}
	}
	if anyManualReason(rep, "line-clamp") {
		t.Errorf("a built-in plugin was reported as lost: %+v", rep.Manual)
	}
}

func TestTailwindV3ItemOnlyForV3(t *testing.T) {
	for name, deps := range map[string]string{
		"v4":      `{"dependencies":{"next":"16.0.0","tailwindcss":"^4.0.0"},"devDependencies":{"@tailwindcss/postcss":"^4.0.0"}}`,
		"none":    `{"dependencies":{"next":"16.0.0"}}`,
		"tag":     `{"dependencies":{"next":"16.0.0","tailwindcss":"latest"}}`,
		"v3or4":   `{"dependencies":{"next":"16.0.0","tailwindcss":"^3.4.0 || ^4.0.0"}}`,
		"too old": `{"dependencies":{"next":"16.0.0","tailwindcss":"^2.2.0"}}`,
	} {
		rep := scanGaps(t, map[string]string{
			"package.json":     deps,
			"src/app/page.tsx": "export default function P() { return <main /> }\n",
		})
		if anyManualReason(rep, "Tailwind v3 project") {
			t.Errorf("%s: reported as v3: %+v", name, rep.Manual)
		}
	}
	// The installed version wins over a loose range.
	rep := scanGaps(t, map[string]string{
		"package.json":                          `{"dependencies":{"next":"16.0.0","tailwindcss":">=3.4.0"}}`,
		"node_modules/tailwindcss/package.json": `{"name":"tailwindcss","version":"4.1.3"}`,
		"src/app/page.tsx":                      "export default function P() { return <main /> }\n",
	})
	if anyManualReason(rep, "Tailwind v3 project") {
		t.Errorf("installed v4 reported as v3: %+v", rep.Manual)
	}
}
