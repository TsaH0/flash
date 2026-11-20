#!/usr/bin/env python3
"""Expands Helix 25.07.1's default keymap (keymap-default.rs.txt, a verbatim
copy of helix-term/src/keymap/default.rs at commit
a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b) into one line per concrete binding:
mode, key sequence (Helix's key names, space-separated), command, and
whether the binding sits in a sticky submode. Aliases ("h" | "left") become
one line each; select mode is the normal keymap with its overrides merged
in, as Helix's `merge_nodes` does. Run: python3 -I expand.py > keys.tsv
"""
import re
import sys
from pathlib import Path

SRC = Path(__file__).with_name("keymap-default.rs.txt").read_text()
TOKEN = re.compile(r'"((?:\\.|[^"\\])*)"|=>|\||\{|\}|,|sticky=true|[A-Za-z_][A-Za-z0-9_]*|//[^\n]*')


def tokens(text):
    for m in TOKEN.finditer(text):
        t = m.group(0)
        if t.startswith("//"):
            continue
        yield ("str", m.group(1).replace('\\"', '"').replace("\\\\", "\\")) if m.group(1) is not None else ("tok", t)


def parse(toks):
    """A `{ "Label" [sticky=true] entries }` node: (sticky, {key: cmd or node})."""
    kind, label = next(toks)
    assert kind == "str", label
    sticky = False
    node = {}
    keys = []
    while True:
        kind, t = next(toks)
        if t == "sticky=true":
            sticky = True
        elif kind == "str":
            keys.append(t)
        elif t == "|" or t == ",":
            continue
        elif t == "=>":
            kind, t = next(toks)
            value = parse(toks) if t == "{" else t
            for k in keys:
                node[k] = value
            keys = []
        elif t == "}":
            return (sticky, node)
        else:
            raise SystemExit(f"unexpected {t!r}")


def section(name):
    start = SRC.index(name)
    toks = tokens(SRC[start:])
    for kind, t in toks:
        if t == "{":
            return parse(toks)
    raise SystemExit(name)


def merge(base, over):
    sticky, node = base
    out = dict(node)
    for k, v in over[1].items():
        if isinstance(v, tuple) and isinstance(out.get(k), tuple):
            out[k] = merge(out[k], v)
        else:
            out[k] = v
    return (sticky, out)


def walk(mode, node, prefix, sticky, out):
    for k, v in node[1].items():
        seq = prefix + [k]
        if isinstance(v, tuple):
            walk(mode, v, seq, sticky or v[0], out)
        else:
            out.append((mode, " ".join(seq), v, "sticky" if sticky else ""))


normal = section("let normal = keymap!(")
select = merge(normal, section("select.merge_nodes(keymap!("))
insert = section("let insert = keymap!(")
rows = []
for mode, tree in (("normal", normal), ("select", select), ("insert", insert)):
    walk(mode, tree, [], False, rows)
w = sys.stdout
w.write("# mode\tkeys\thelix-command\tsticky\n")
for r in rows:
    w.write("\t".join(r) + "\n")
