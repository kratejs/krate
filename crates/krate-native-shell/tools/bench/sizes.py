#!/usr/bin/env python3
"""Where the size of a shell goes, by crate, from its symbol table.

    sizes.py BINARY [--minus OTHER] [--build DIR] [--top 40]

BINARY has its symbols. Functions of C are given to the static library of the
build directory (target/shell/build) that defines them. Generic code counts for
the crate that is named first in its symbol, so code that a crate made another
one generate counts for the other. --minus takes off what OTHER has.
"""
import argparse
import collections
import glob
import os
import re
import subprocess


def nm(*args):
    return subprocess.run(["nm", *args], capture_output=True, text=True).stdout.splitlines()


def libraries(build):
    owner = {}
    for path in glob.glob(os.path.join(build, "*/out/**/*.a"), recursive=True):
        crate = re.sub(r"-[0-9a-f]{16}$", "", path[len(build):].strip("/").split("/")[0])
        for line in nm("--defined-only", path):
            f = line.split()
            if len(f) == 3:
                owner.setdefault(f[2], crate)
    return owner


CRATE = re.compile(r"(?:[<&(\[*]|dyn |mut |const |impl )*([A-Za-z_]\w*)::")


def crate_of(name, owner):
    plain = name.split(".")[0]
    if plain in owner:
        return owner[plain] + " (C)"
    m = CRATE.match(name)
    return m[1] if m else "other"


def sizes(binary, owner):
    code, data = collections.Counter(), collections.Counter()
    seen = set()
    for line in nm("-S", "-C", "--defined-only", binary):
        f = line.split(None, 3)
        if len(f) < 4 or len(f[1]) != 16 or f[0] in seen:
            continue
        seen.add(f[0])
        (code if f[2] in "tTwW" else data)[crate_of(f[3], owner)] += int(f[1], 16)
    return code, data


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("binary")
    ap.add_argument("--minus")
    ap.add_argument("--build", default="target/shell/build")
    ap.add_argument("--top", type=int, default=40)
    args = ap.parse_args()
    owner = libraries(args.build)
    code, data = sizes(args.binary, owner)
    if args.minus:
        c, d = sizes(args.minus, owner)
        code.subtract(c)
        data.subtract(d)
    both = collections.Counter({k: code[k] + data[k] for k in {*code, *data}})
    print(f"named: code {sum(code.values()) / 1024:.0f} KiB, data {sum(data.values()) / 1024:.0f} KiB")
    print(f"{'crate':32} {'code KiB':>9} {'data KiB':>9}")
    for name, _ in both.most_common(args.top):
        print(f"{name:32} {code[name] / 1024:9.0f} {data[name] / 1024:9.0f}")


if __name__ == "__main__":
    main()
