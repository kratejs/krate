package build

import (
	"strings"
	"testing"
)

func TestInjectIslandTagsAliasesWhenNameIsAlsoAValue(t *testing.T) {
	src := "export default function P() { const i = new Image(); return <p><Image src=\"/a.png\" /><Link href=\"/x\">x</Link></p>; }"
	got := injectIslandTags(src)
	if !strings.Contains(got, "Image as __krateTag_Image") {
		t.Errorf("Image is not imported under an alias:\n%s", got)
	}
	if !strings.Contains(got, "<__krateTag_Image src") || strings.Contains(got, "<Image") {
		t.Errorf("the JSX tag is not rewritten:\n%s", got)
	}
	if !strings.Contains(got, "new Image()") {
		t.Errorf("the constructor call changed:\n%s", got)
	}
	if !strings.Contains(got, "import { Link, Image as __krateTag_Image }") || !strings.Contains(got, "<Link href") || !strings.Contains(got, "</Link>") {
		t.Errorf("Link, used only as a tag, keeps its name:\n%s", got)
	}
}

func TestInjectIslandTagsKeepsNameWhenOnlyTags(t *testing.T) {
	src := "export default () => <Image src=\"/a.png\" alt={window.Image ? 'x' : 'y'} />;"
	got := injectIslandTags(src)
	if !strings.HasPrefix(got, "import { Image } from") || !strings.Contains(got, "<Image src") {
		t.Errorf("a module that uses Image only as a tag changed:\n%s", got)
	}
}

func TestInjectServerGlobalsAliasesWhenNameIsAlsoAValue(t *testing.T) {
	src := "export default () => { const i = new Image(); return <Image src=\"/a.png\" />; };"
	got := injectServerGlobals(src)
	if !strings.HasPrefix(got, "import { Image as __krateTag_Image } from '@krate/runtime/server';\n") || !strings.Contains(got, "new Image()") || !strings.Contains(got, "<__krateTag_Image src") {
		t.Errorf("server globals shadow the Image constructor:\n%s", got)
	}
	if twice := injectServerGlobals(got); twice != got {
		t.Errorf("injecting twice changes the module:\n%s", twice)
	}
}
