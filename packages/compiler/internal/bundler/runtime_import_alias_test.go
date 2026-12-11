package bundler

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
)

// An aliased runtime import is bound under its runtime name, since client
// code reads the runtime globals by that name.
func TestRuntimeImportAliasUsesRuntimeName(t *testing.T) {
	prog := parseProg(t, `
		import { useRouter as useAppRouter, usePathname } from '@krate/runtime';
		export function useNav() {
			const r = useAppRouter();
			return { path: usePathname(), go: (href) => r.push(href) };
		}
	`)
	renameReservedBindings(prog)
	out := astprint.Print(prog)
	if strings.Contains(out, "useAppRouter") || !strings.Contains(out, "const r = useRouter()") {
		t.Errorf("alias not bound under the runtime name:\n%s", out)
	}
}

// A project binding named like a runtime hook (declared, or imported from a
// project file) is renamed, so hydration code that calls the runtime hook is
// never captured by it.
func TestProjectBindingNamedLikeRuntimeHookIsRenamed(t *testing.T) {
	prog := parseProg(t, `
		import { useRouter as useAppRouter } from '@krate/runtime';
		import { useParams } from './params';
		export function useRouter() { return useAppRouter(); }
		export function usePage() { return [useRouter(), useParams()]; }
	`)
	renameReservedBindings(prog)
	out := astprint.Print(prog)
	for _, want := range []string{"function useRouter$u()", "return useRouter()", "useRouter$u()", "useParams$u()", "useParams as useParams$u", "useRouter$u as useRouter"} {
		if !strings.Contains(out, want) {
			t.Errorf("output lacks %q:\n%s", want, out)
		}
	}
}

// An aliased built-in tag (`import { Image as NextImage }`) is bound under the
// tag name, so <NextImage> is lowered as the built-in; a project component
// named like the tag is renamed out of the way.
func TestRuntimeBuiltinTagAliasUsesTagName(t *testing.T) {
	prog := parseProg(t, `
		import { Image as NextImage } from '@krate/runtime';
		const Image = (props) => <NextImage src="/a.png" {...props} />;
		export default Image;
	`)
	renameReservedBindings(prog)
	out := astprint.Print(prog)
	for _, want := range []string{"<Image src=", "const Image$u =", "import { Image } from"} {
		if !strings.Contains(out, want) {
			t.Errorf("output lacks %q:\n%s", want, out)
		}
	}
	if strings.Contains(out, "NextImage") {
		t.Errorf("alias left in place:\n%s", out)
	}
}
