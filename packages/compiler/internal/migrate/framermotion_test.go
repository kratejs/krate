package migrate

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

const motionHero = `"use client";

import { motion, AnimatePresence, useScroll, useTransform, type Variants } from "framer-motion";
import { useState } from "react";

const list: Variants = { hidden: { opacity: 0 }, show: { opacity: 1, transition: { staggerChildren: 0.1 } } };

export default function Hero() {
  const [open, setOpen] = useState(false);
  const { scrollYProgress } = useScroll();
  const width = useTransform(scrollYProgress, [0, 1], ["0%", "100%"]);
  return (
    <motion.section variants={list} initial="hidden" animate="show" style={{ width }}>
      <AnimatePresence>{open && <motion.p exit={{ opacity: 0 }}>hi</motion.p>}</AnimatePresence>
      <button onClick={() => setOpen(!open)}>toggle</button>
    </motion.section>
  );
}
`

const motionCard = `"use client";
import { motion } from 'motion/react';
import { animate, stagger } from "motion";
export function Card() {
  return <motion.div whileHover={{ scale: 1.05 }} onClick={() => animate("li", { opacity: 1 }, { delay: stagger(0.1) })} />;
}
`

func motionProject(t *testing.T, card string) string {
	t.Helper()
	root := t.TempDir()
	for rel, body := range map[string]string{
		"package.json":            `{"dependencies":{"next":"16.0.0","react":"19.3.1","react-dom":"19.3.1","framer-motion":"12.23.24","motion":"12.23.24","@krate/runtime":"0.5.0"}}`,
		"tsconfig.json":           `{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}`,
		"src/components/hero.tsx": motionHero,
		"src/components/card.tsx": card,
		"src/app/page.tsx":        "import Hero from '@/components/hero';\nimport { Card } from '@/components/card';\nexport default function P() { return <main><Hero /><Card /></main>; }\n",
		"src/app/layout.tsx":      "export default function L({ children }: { children: any }) { return <html><body>{children}</body></html>; }\n",
		"src/lib/plain.ts":        "export const motionless = 1;\n",
	} {
		writeNextFile(t, root, rel, body)
	}
	return root
}

func TestMigrateFramerMotionToKrateMotion(t *testing.T) {
	rep, err := ScanNextWithOptions(motionProject(t, motionCard), ScanOptions{})
	if err != nil {
		t.Fatal(err)
	}
	hero := plannedBody(t, rep, "src/components/hero.tsx")
	if !strings.Contains(hero, `import { motion, AnimatePresence, useScroll, useTransform, type Variants } from "@krate/motion";`) || strings.Contains(hero, "framer-motion") {
		t.Errorf("hero not rewritten:\n%s", hero)
	}
	card := plannedBody(t, rep, "src/components/card.tsx")
	if !strings.Contains(card, `import { motion } from '@krate/motion';`) || !strings.Contains(card, `import { animate, stagger } from "@krate/motion";`) {
		t.Errorf("card not rewritten:\n%s", card)
	}
	var pkg struct {
		Dependencies map[string]string `json:"dependencies"`
	}
	if err := json.Unmarshal([]byte(plannedBody(t, rep, "package.json")), &pkg); err != nil {
		t.Fatal(err)
	}
	if pkg.Dependencies["@krate/motion"] == "" {
		t.Errorf("@krate/motion was not added: %v", pkg.Dependencies)
	}
	if !warned(rep, "moved 2 modules from framer-motion to @krate/motion") {
		t.Errorf("missing summary warning: %v", rep.Warnings)
	}
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "motion") {
			t.Errorf("unexpected manual item %+v", m)
		}
	}
}

func TestMigrateFramerMotionKeepsItForUnsupportedAPIs(t *testing.T) {
	card := `"use client";
import { motion, useInstantLayoutTransition } from "framer-motion";
export function Card() { const go = useInstantLayoutTransition(); return <motion.div onClick={() => go()} />; }
`
	rep, err := ScanNextWithOptions(motionProject(t, card), ScanOptions{})
	if err != nil {
		t.Fatal(err)
	}
	for _, f := range rep.Files {
		if strings.Contains(string(f.Content), "@krate/motion") {
			t.Errorf("%s was rewritten to @krate/motion although the project is blocked:\n%s", f.Source, f.Content)
		}
	}
	if !warned(rep, "kept framer-motion in 2 modules") {
		t.Errorf("missing warning: %v", rep.Warnings)
	}
	found := false
	for _, m := range rep.Manual {
		if strings.Contains(m.Reason, "useInstantLayoutTransition") {
			found = true
		}
	}
	if !found {
		t.Errorf("no manual item names the API: %+v", rep.Manual)
	}
}

func TestKrateMotionNamesExist(t *testing.T) {
	pkg := filepath.Join("..", "..", "..", "motion", "src")
	read := func(dirs ...string) string {
		var src strings.Builder
		for _, dir := range dirs {
			entries, err := os.ReadDir(dir)
			if err != nil {
				t.Skipf("packages/motion not found: %v", err)
			}
			for _, e := range entries {
				if e.IsDir() || strings.Contains(e.Name(), ".test.") {
					continue
				}
				data, err := os.ReadFile(filepath.Join(dir, e.Name()))
				if err != nil {
					t.Fatal(err)
				}
				src.Write(data)
				src.WriteByte('\n')
			}
		}
		return src.String()
	}
	exported := func(all, name string) bool {
		decl := regexp.MustCompile(`export\s+(?:declare\s+)?(?:const|function|class|interface|type|namespace|let|var)\s+` + regexp.QuoteMeta(name) + `\b`)
		listed := regexp.MustCompile(`export\s+(?:type\s+)?(?:\*\s+as\s+` + regexp.QuoteMeta(name) + `\b|\{[^}]*\b` + regexp.QuoteMeta(name) + `\b[^}]*\})`)
		typeAll := strings.Contains(all, "export type * from './types.js'") || strings.Contains(all, "export type * from '../types.js'")
		return decl.MatchString(all) || listed.MatchString(all) || typeAll && regexp.MustCompile(`export\s+(?:interface|type)\s+`+regexp.QuoteMeta(name)+`\b`).MatchString(read(pkg))
	}
	krateEntry := read(pkg)
	island := read(filepath.Join(pkg, "island"))
	for name := range krateMotionNames {
		if !exported(krateEntry, name) {
			t.Errorf("@krate/motion does not export %s", name)
		}
		if !exported(island, name) {
			t.Errorf("@krate/motion/island does not export %s", name)
		}
	}
}
