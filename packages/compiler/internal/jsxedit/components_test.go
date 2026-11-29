package jsxedit

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestComponents(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/components/Card.tsx": readTestdata(t, "card.tsx"),
		"src/components/Button.tsx": `type Size = "sm" | "lg";
interface Base { disabled?: boolean }
export interface ButtonProps extends Base {
  variant: "primary" | "ghost" | 'link';
  size?: Size;
  onClick?: (e: MouseEvent) => void
  label: string
}
export default function Button({ variant, label }: ButtonProps) {
  return <button class={variant}>{label}</button>;
}
export const Chip = ({ tone = "a" }: { tone?: "a" | "b"; count: number }) => <span>{tone}</span>;
const Hidden = () => <i />;
export function helper() { return 1; }
`,
		"src/components/Badge.tsx": `import type { ComponentProps } from "react";
type BadgeProps = ComponentProps<"span"> & { label: string };
export function Badge({ label }: BadgeProps) { return <span>{label}</span>; }
`,
		"src/pages/index.tsx": `import Button, { Chip } from "../components/Button";
import * as C from "@/components/Card";
export default function Home() {
  return <main><Button variant="ghost" label="a" /><Button variant="link" label="b" /><Chip count={1} /><C.Card items={[]} /></main>;
}
`,
	}
	list := Components(files, nil)
	by := map[string]ComponentInfo{}
	for _, c := range list {
		by[c.File+"#"+c.Name] = c
	}
	dump := func(v any) string {
		var b strings.Builder
		enc := json.NewEncoder(&b)
		enc.SetEscapeHTML(false)
		_ = enc.Encode(v)
		return strings.TrimSpace(b.String())
	}
	btn, ok := by["src/components/Button.tsx#Button"]
	if !ok || btn.Export != "default" || btn.Usages != 2 || btn.PropsType != "ButtonProps" {
		t.Fatalf("Button: %s", dump(btn))
	}
	want := `[{"name":"disabled","type":"boolean","optional":true},{"name":"variant","type":"\"primary\" | \"ghost\" | 'link'","optional":false,"options":["primary","ghost","link"]},{"name":"size","type":"Size","optional":true},{"name":"onClick","type":"(e: MouseEvent) => void","optional":true},{"name":"label","type":"string","optional":false}]`
	if got := dump(btn.Props); got != want {
		t.Errorf("Button props:\n got %s\nwant %s", got, want)
	}
	chip := by["src/components/Button.tsx#Chip"]
	if chip.Usages != 1 || dump(chip.Props) != `[{"name":"tone","type":"\"a\" | \"b\"","optional":true,"options":["a","b"]},{"name":"count","type":"number","optional":false}]` {
		t.Errorf("Chip: %s", dump(chip))
	}
	if _, ok := by["src/components/Button.tsx#Hidden"]; ok {
		t.Error("an unexported component is listed")
	}
	if _, ok := by["src/components/Button.tsx#helper"]; ok {
		t.Error("a function that renders no JSX is listed")
	}
	card := by["src/components/Card.tsx#Card"]
	if card.Usages != 1 || dump(card.Props) != `[{"name":"items","type":"T[]","optional":false},{"name":"tone","type":"\"info\" | \"warn\"","optional":true,"options":["info","warn"]}]` {
		t.Errorf("Card: %s", dump(card))
	}
	badge := by["src/components/Badge.tsx#Badge"]
	if dump(badge.Props) != `[{"name":"label","type":"string","optional":false}]` || dump(badge.Unresolved) != `["ComponentProps<\"span\">"]` {
		t.Errorf("Badge: %s", dump(badge))
	}
}
