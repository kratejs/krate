#!/usr/bin/env python3
"""Writes a large synthetic class corpus for the Tailwind parity check.

Every utility prefix and keyword that the Go generator compares against
(string literals in internal/css/tailwind*.go and tw_*.go) is combined with
a set of values, modifiers, variants, negation and the important flag.

Usage: gen_tailwind_corpus.py <repo> <out-file>
"""
import glob
import re
import sys

repo, out = sys.argv[1], sys.argv[2]
src = ""
for f in sorted(glob.glob(repo + "/packages/compiler/internal/css/tailwind*.go") + glob.glob(repo + "/packages/compiler/internal/css/tw_*.go")):
    if not f.endswith("_test.go"):
        src += open(f).read()

lits = set(re.findall(r'"([a-z@*][a-z0-9@*-]{0,40})"', src))
prefixes = sorted({l for l in lits if l.endswith("-")} | {l + "-" for l in lits if "-" in l or len(l) > 1})
words = sorted(l for l in lits if not l.endswith("-"))

values = [
    "0", "1", "2", "2.5", "4", "13", "96", "100", "0.25", "007", "1/2", "3/4", "2/3", "full", "auto", "px",
    "none", "screen", "dvh", "lh", "min", "max", "fit", "prose", "xs", "sm", "md", "lg", "xl", "2xl", "3xl",
    "7xl", "inner", "inherit", "current", "transparent", "white", "black", "red-500", "blue-950", "zinc-50",
    "initial", "reverse", "x", "y", "t", "b", "s", "e", "inset", "solid", "dashed", "wavy", "center",
    "top-left", "baseline", "first", "last", "normal", "linear", "in-out", "spin", "bounce", "tight",
    "widest", "loose", "bold", "mono", "sans", "contain", "cover", "both", "always", "safe", "square",
    "video", "subgrid", "span-2", "span-full", "start-1", "end-3", "to-r", "from-font", "45", "180",
    "[10px]", "[#fff]", "[#ffffff80]", "[calc(100%-2px)]", "[var(--x)]", "(--x)", "(length:--x)",
    "(color:--c)", "[length:var(--x)]", "[color:var(--x)]", "[url(a.png)]", "[1fr_2fr]", "['a_b']",
    "[50%]", "[3]", "[1.5]", "[red]", "[thin]", "[0_0_1px_red]", "[min(1px,2px)]", "[a,b]", "[]",
    "[(]", "[x;y]", "[{}]",
]
mods = ["/50", "/[0.5]", "/(--a)", "/loose", "/6", "/oklch", "/[37%]", "/101", "/x"]
variants = ["", "hover:", "md:", "dark:", "group-hover:", "max-lg:", "[&_p]:", "*:", "not-first:", "@md:", "data-[x]:"]

classes = set()
for p in prefixes:
    for v in values:
        base = p + v
        classes.add(base)
        classes.add("-" + base)
        classes.add(base + "!")
    for m in mods:
        classes.add(p + "red-500" + m)
        classes.add(p + "[#123]" + m)
        classes.add(p + "lg" + m)
        classes.add(p + "4" + m)
for w in words:
    classes.add(w)
    classes.add("-" + w)
    for v in variants:
        classes.add(v + w)
        classes.add(v + w + ":p-1")
for v in variants:
    for p in prefixes[::7]:
        classes.add(v + p + "4")
        classes.add(v + "!" + p + "[3px]")
classes = sorted(c for c in classes if "\n" not in c)
with open(out, "w") as f:
    f.write("\n".join(classes) + "\n")
print(len(prefixes), "prefixes,", len(words), "words,", len(classes), "classes")
