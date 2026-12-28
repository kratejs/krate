#!/usr/bin/env python3
"""Tables of the stacks that sampler.c wrote.

    samples.py BINARY FILE... [--top 25] [--under TEXT] [--main]

BINARY is the shell with its symbols. Every sample goes to one part: the
innermost frame that belongs to a part decides. Time of the script engine is
split by the script whose function runs: the DOM layer (krate:prelude) or the
page. --under keeps the samples that have TEXT in a frame, --main those of the
thread that had the first sample of a script or the most samples. --between has
two times in milliseconds after the file PREFIX.begin says the thing began. The
share of that time in which the main thread had the processor comes with it: the
rest of it waited.
"""
import argparse
import bisect
import collections
import os
import re
import subprocess

# In this order for one frame; the first frame from the inside that matches decides.
PARTS = [
    ("raster", r"^<?(vello_cpu|vello_common|fearless_simd|glifo|peniko)|krate_doc::tiles::rasterize|krate_doc::filter"),
    ("blit", r"krate_soft::blit"),
    ("present", r"^<?(softbuffer|x11rb|winit|as_raw_xcb)"),
    ("tiles", r"krate_doc::tiles"),
    ("record", r"^<?(blitz_paint|anyrender)|krate_doc::paint"),
    ("text layout", r"^<?(parley|harfrust|swash|fontique|skrifa|read_fonts|parlance)"),
    ("layout", r"^<?(taffy|stylo_taffy)|blitz_dom::(layout|resolve::.*layout|stylo_to)"),
    ("css parsing", r"^<?(cssparser|style::(stylesheets|parser|properties::declaration_block::parse))|parse_stylesheet|from_str.*Stylesheet"),
    ("style", r"^<?(style|selectors|stylo|stylo_dom|servo_arc|rayon)\b|blitz_dom::(stylo|traversal|restyle|invalid)"),
    ("html parsing", r"^<?(html5ever|markup5ever|blitz_html|tendril|web_atoms)"),
    ("box building", r"blitz_dom::(layout::construct|resolve)"),
    ("dom", r"^<?(blitz_dom|krate_doc)"),
    ("crossing", r"^<?(krate_script|rquickjs)"),
    ("js gc", r"^(JS_RunGC|gc_|mark_children|JS_MarkValue|js_trigger_gc|free_zero_refcount)"),
    ("js compile", r"^(__JS_Eval|JS_Eval|js_parse|js_create_function|resolve_|next_token|js_compile|emit_|add_scope|js_std_eval|JS_EvalFunction)"),
    ("regexp", r"^(lre_|js_regexp)"),
    ("js run", r"^(JS_|js_|__JS|free_atom|find_|add_property|async_func|map_)"),
    ("shell", r"^<?(krate_shell|krate_native|krate_soft|tokio|hyper|http)"),
]
PARTS = [(n, re.compile(r)) for n, r in PARTS]
PRELUDE = "krate:prelude"


class Symbols:
    def __init__(self, binary):
        text = subprocess.run(["nm", "-C", "--defined-only", "-n", binary], capture_output=True, text=True).stdout
        self.file = os.path.basename(binary)
        self.at, self.names = [], []
        for line in text.splitlines():
            fields = line.split(" ", 2)
            if len(fields) == 3 and fields[1] in "tTwW":
                self.at.append(int(fields[0], 16))
                self.names.append(re.sub(r"::h[0-9a-f]{16}$", "", fields[2]))
        heads = subprocess.run(["readelf", "-lW", binary], capture_output=True, text=True).stdout
        self.loads = [(int(m[1], 16), int(m[2], 16), int(m[3], 16)) for m in
                      re.finditer(r"LOAD\s+(0x\w+) (0x\w+) 0x\w+ (0x\w+)", heads)]

    def name(self, offset):
        for start, address, size in self.loads:
            if start <= offset < start + size:
                offset += address - start
                break
        i = bisect.bisect_right(self.at, offset) - 1
        return self.names[i] if i >= 0 else "?"


def read(path, symbols):
    lines = open(path, errors="replace").read().split("\n")
    cut = lines.index("maps")
    maps = []
    exe = None
    for line in lines[cut + 1:]:
        f = line.split(None, 5)
        if len(f) < 5 or "x" not in f[1]:
            continue
        a, b = (int(v, 16) for v in f[0].split("-"))
        file = f[5] if len(f) > 5 else "anon"
        exe = exe or file
        maps.append((a, b, int(f[2], 16), file))
    known = {}

    def name(address):
        if address not in known:
            known[address] = "?"
            for a, b, offset, file in maps:
                if a <= address < b:
                    known[address] = (symbols.name(address - a + offset) if os.path.basename(file) == symbols.file or "krate-shell" in file
                                      else f"[{file.rsplit('/', 1)[-1]}]")
        return known[address]

    out = []
    for line in lines[:cut]:
        native, _, script = line.partition("|")
        f = native.split()
        # The first frames are the handler and what the kernel puts under it.
        frames = [name(int(a, 16) - (i > 0)) for i, a in enumerate(f[4:])]
        calls = script.split()
        out.append((int(f[0]), frames, list(zip(calls[::2], calls[1::2])), float(f[1])))
    return out


def part(frames, calls):
    for frame in frames:
        for name, pattern in PARTS:
            if pattern.search(frame):
                if name in ("js run", "crossing") and calls:
                    where = "DOM layer" if calls[0][1].startswith(PRELUDE) else "page"
                    return f"{name}, {where}" if name == "js run" else name
                return name
    return "other"


def table(title, counts, total, top):
    print(f"\n{title}")
    # What is around every sample tells nothing.
    kept = [(k, n) for k, n in counts.most_common() if n < 0.97 * total or not title.endswith("they call")]
    for name, n in kept[:top]:
        print(f"{100 * n / total:6.1f}%  {name[:150]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("binary")
    ap.add_argument("files", nargs="+")
    ap.add_argument("--top", type=int, default=25)
    ap.add_argument("--under", default="")
    ap.add_argument("--main", action="store_true")
    ap.add_argument("--between", nargs=2, type=float)
    ap.add_argument("--period", type=float, default=4, help="milliseconds of processor time between samples")
    args = ap.parse_args()
    symbols = Symbols(args.binary)
    samples = []
    for n, path in enumerate(args.files):
        found = read(path, symbols)
        if args.between:
            begin = float(open(os.path.splitext(path)[0] + ".begin").read())
            found = [s for s in found if args.between[0] <= s[3] - begin < args.between[1]]
        threads = collections.Counter(t for t, _, _, _ in found)
        with_script = collections.Counter(t for t, _, c, _ in found if c)
        own = (with_script or threads).most_common(1)[0][0]
        # Threads of another run are others; the main thread is 0 in all.
        samples += [(0 if t == own else (n, t), f, c) for t, f, c, _ in found]
    main_thread = 0
    threads = collections.Counter(t for t, _, _ in samples)
    print(f"{len(samples)} samples, {threads[main_thread]} of the main thread, {len(threads)} threads")
    if args.between:
        # The kernel looks at the clock of a process 250 times a second.
        wall = (args.between[1] - args.between[0]) * len(args.files)
        print(f"the main thread ran {100 * threads[main_thread] * args.period / wall:.0f}% of the time")
    if args.main:
        samples = [s for s in samples if s[0] == main_thread]
    if args.under:
        samples = [s for s in samples if any(args.under in f for f in s[1])]
        print(f"{len(samples)} under {args.under}")
    total = max(len(samples), 1)
    parts, own, inside, functions, in_calls = (collections.Counter() for _ in range(5))
    for _, frames, calls in samples:
        parts[part(frames, calls)] += 1
        if frames:
            own[frames[0]] += 1
        for f in set(frames):
            inside[f] += 1
        if calls:
            functions["%s %s" % calls[0]] += 1
        for c in set(calls):
            in_calls["%s %s" % c] += 1
    table("Parts", parts, total, 40)
    table("Functions, own time", own, total, args.top)
    table("Functions, with what they call", inside, total, args.top * 2)
    table("Script functions, own time and native calls", functions, total, args.top)
    table("Script functions, with what they call", in_calls, total, args.top)


if __name__ == "__main__":
    main()
