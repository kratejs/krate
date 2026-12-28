#!/usr/bin/env python3
"""Compares the accessibility trees of krate-headless with those of Chromium.

  compare.py <krate-headless> <dist> <chromium's out dir> <page.html>... [--verbose]

Nodes are matched in the order of the document by role and name. A node counts as the
same when its role and its name are; what it is in, its description, value and states
are counted on their own.

Ways of saying the same are made alike first (`alike`): they are the differences of
form that were looked at and are meant.
"""

import collections
import difflib
import json
import subprocess
import sys

STATES = [
    "description", "value", "focusable", "disabled", "readonly", "required", "multiselectable",
    "modal", "busy", "atomic", "checked", "pressed", "expanded", "selected", "level", "valuemin",
    "valuemax", "url", "live", "invalid", "roledescription",
]
FIELDS = {"textbox", "searchbox", "spinbutton", "combobox", "Date", "DateTime", "InputTime"}
RANGES = {"slider", "progressbar", "meter", "spinbutton", "scrollbar"}
# ARIA: the children of these are presentational. Chromium keeps the texts of some.
LEAVES = {"option", "radio", "checkbox", "switch", "menuitemcheckbox", "menuitemradio", "separator"}


def ours(binary, root, page):
    run = subprocess.run(
        [binary, "--root", root, "--page", page, "--viewport", "1280x800"],
        input="settle\nax\nquit\n", capture_output=True, text=True, check=True,
    )
    line = [l for l in run.stdout.splitlines() if l.startswith("ok {")][-1]
    return json.loads(line[3:].replace("https://app.localhost", ""))


def number(text):
    try:
        return round(float(text), 4)
    except (TypeError, ValueError):
        return text


def alike(node):
    role = node["role"]
    # Chromium has this around the options of a closed list.
    children = []
    for child in node.get("children", []):
        children += child.get("children", []) if child["role"] == "MenuListPopup" else [child]
    # The text of a field is a node of its own there, and part of the field here.
    if role in FIELDS or role in LEAVES:
        children = [c for c in children if c["role"] not in ("StaticText", "ListMarker")]
    node["children"] = children
    # The marker of what is no list item is a plain text there.
    if role == "ListMarker":
        node["role"] = "StaticText"
    if role == "image":
        node.pop("url", None)
    if node.get("invalid") == "false":
        node.pop("invalid")
    if role in RANGES:
        node["value"] = number(node.get("valuenow", node.get("value")))
        for end in ("valuemin", "valuemax"):
            node[end] = number(node.get(end))
    # A description that repeats the name is left out here.
    words = lambda text: " ".join((text or "").split())
    if words(node.get("description")) == words(node.get("name")):
        node.pop("description", None)
    for child in children:
        alike(child)
    return node


def flat(node, parent="", out=None):
    out = [] if out is None else out
    name = " ".join(node.get("name", "").split())
    out.append((node["role"], name, parent, node))
    for child in node.get("children", []):
        flat(child, node["role"], out)
    return out


def main():
    args = [a for a in sys.argv[1:] if a != "--verbose"]
    verbose = "--verbose" in sys.argv
    binary, root, theirs, *pages = args
    total = collections.Counter()
    kinds = collections.Counter()
    for page in pages:
        a = flat(alike(json.load(open(f"{theirs}/{page.replace('/', '_')}.json"))))
        b = flat(alike(ours(binary, root, page)))
        keys = [[n[:2] for n in side] for side in (a, b)]
        match = difflib.SequenceMatcher(None, *keys, autojunk=False)
        count = collections.Counter(chromium=len(a), krate=len(b))
        for op, i0, i1, j0, j1 in match.get_opcodes():
            if op != "equal":
                for sign, side in (("-", a[i0:i1]), ("+", b[j0:j1])):
                    for role, name, parent, _ in side:
                        kinds[f"{sign} {role}"] += 1
                        if verbose:
                            print(f"{page}: {sign} {role} {name[:70]!r} in {parent}")
                continue
            for (role, name, pa, na), (_, _, pb, nb) in zip(a[i0:i1], b[j0:j1]):
                count["same"] += 1
                count["in another"] += pa != pb
                if pa != pb and verbose:
                    print(f"{page}: ~ {role} {name[:50]!r} is in {pb}, not {pa}")
                for state in STATES:
                    x, y = na.get(state), nb.get(state)
                    if x is None and y is None:
                        continue
                    if isinstance(x or "", str) and isinstance(y or "", str):
                        x, y = (" ".join((v or "").split()) or None for v in (x, y))
                    count["states"] += 1
                    if x == y:
                        count["same states"] += 1
                    else:
                        kinds[f"~ {role} {state}"] += 1
                        if verbose:
                            print(f"{page}: ~ {role} {name[:50]!r} {state}: {x!r} here {y!r}")
        total.update(count)
        print(page, dict(count))
    print("total", dict(total))
    for kind, n in kinds.most_common(60):
        print(f"{n:6} {kind}")


main()
