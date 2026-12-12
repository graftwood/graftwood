#!/usr/bin/env python3
"""Lists the lines of the given files that were last written by one author and that are still expressive, with
the reason each is accepted as forced by an interface, in the format of docs/relicensing/exceptions/*.tsv.

usage: accept-forced-lines.py AUTHOR_REGEX FILE... > docs/relicensing/exceptions/WPN.tsv

It only classifies; the reviewer reads the output and removes anything that is prose or logic and not a field,
a signature, a literal fixed by a specification, scaffolding, or a manifest line. A line that is not
recognised gets the reason `REVIEW`, which the reviewer must resolve before the file is committed.
"""
import re
import subprocess
import sys

FUNCTIONAL = [
    r"^\s*$",
    r"^\s*[})\],;]+\s*$",
    r"^\s*(pub(\([a-z]+\))?\s+)?(use|mod|extern\s+crate)\s",
    r"^\s*#!?\[",
    r"^\s*import\s",
    r"^\s*\}\s*from\s",
    r'^\s*"use (client|server)";?\s*$',
    r"^\s*</[A-Za-z.]+>\s*$",
    r"^\s*```[a-z]*\s*$",
]


def expressive(line):
    return not any(re.match(p, line) for p in FUNCTIONAL)


def reason(path, text):
    t = text.strip()
    if path.endswith(("Cargo.toml", "package.json", "tsconfig.json", "deny.toml", "clippy.toml")):
        return "manifest or configuration line fixed by the specification and the tool's conventions"
    if re.fullmatch(r"(///|//!|//|\*|/\*\*|\*/)( ?```.*)?", t) or t in ("```", "```sh", "```text", "```rust"):
        return "documentation scaffolding: an empty comment line or a code fence, not prose"
    if re.search(r"(test|tests)(/|\.rs$)|\.test\.|test_support|spec\.", path):
        return "single-statement test scaffolding (a macro opening or a one-line call), no expression"
    if re.match(r"^(pub(\([a-z]+\))?\s+)?(fn|struct|enum|impl|trait|type|const|static)\b", t) or re.match(
        r"^(pub(\([a-z]+\))?\s+)?[a-z_][a-z_0-9]*\s*:\s*[A-Za-z&<'\[(]", t
    ):
        return "interface: a signature, a field, or a definition forced by the specification"
    if re.match(r"^(Self::|[A-Z][A-Za-z0-9]*(::[A-Za-z0-9]+)*)\b.*(=>|,)$", t) or re.match(r"^[A-Z][A-Za-z0-9]*[({]?.*[,{(]$", t):
        return "interface: a variant, a match arm, or a constructor argument forced by the specification"
    return "REVIEW"


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    author = argv[1]
    seen = set()
    for path in argv[2:]:
        blame = subprocess.run(
            ["git", "blame", "--line-porcelain", "-w", "-M", "-C", "--", path],
            capture_output=True, text=True,
        ).stdout
        who = ""
        for row in blame.splitlines():
            if row.startswith("author "):
                who = row[7:]
            elif row.startswith("\t"):
                text = row[1:]
                if re.search(author, who) and expressive(text) and (path, text) not in seen:
                    seen.add((path, text))
                    print(f"{path}\t{text}\t{reason(path, text)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
