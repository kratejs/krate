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
