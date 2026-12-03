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
