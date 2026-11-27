"""Key -> test table for the Stage 11b reports: the manifest's S/E/P/F
rows of the gates named after the root (default 11b-1: `keytable.py .`;
11b-2: `keytable.py . 11b-2`; both: `keytable.py . 11b-1 11b-2`) and the
tests whose covers(...) calls claim them (the same scan as
editor::parity_tests::claims)."""
import pathlib, re, sys
root = pathlib.Path(sys.argv[1])
gates = set(sys.argv[2:]) or {"11b-1"}
src = root / "crates/flash-core/src"
claims = {}


def literals(s):
    """The string literals before the first `]` outside a literal (as
    parity_tests::string_literals reads them)."""
    out, i = [], 0
    while i < len(s):
        c = s[i]
        if c == "]":
            return out
        if c == '"':
            lit, i = "", i + 1
            while s[i] != '"':
                if s[i] == "\\":
                    i += 1
                lit += s[i]
                i += 1
            out.append(lit)
        i += 1
    raise SystemExit("covers without ]")


for path in sorted(src.rglob("*.rs")):
    if path.name in ("parity_tests.rs", "test_keys.rs"):
        continue
    text = path.read_text()
    for m in re.finditer(r"covers\(\s*[^,]+,\s*&\[", text):
        # A test's own `fn`, at a line's start: not `fn` inside a string
        # (a test document's text) before the `covers` call.
        fns = [f for f in re.finditer(r"(?m)^[ \t]*fn (\w+)", text[: m.start()])]
        name = f"{path.stem}::{fns[-1].group(1)}" if fns else path.stem
        for lit in literals(text[m.end():]):
            claims.setdefault(lit, set()).add(name)
rows = []
for line in (root / "docs/reference/helix-25.07.1/parity.tsv").read_text().splitlines():
    if line.startswith("#") or not line:
        continue
    mode, keys, helix, cls, target, _today, gate, note = line.split("\t")
    if cls in "SEPF" and gate in gates:
        rows.append((mode, keys, cls, target, sorted(claims.get(f"{mode} {keys}", ()))))
missing = [r for r in rows if not r[4]]
print(f"<!-- generated: {len(rows)} rows, {len(missing)} unclaimed -->")
print("| mode | keys | class | target | claimed by |")
print("|---|---|---|---|---|")
for mode, keys, cls, target, tests in rows:
    k = keys.replace("|", "\\|").replace("`", "\\`")
    print(f"| {mode} | `{k}` | {cls} | {target} | {', '.join(tests) or '**none**'} |")
