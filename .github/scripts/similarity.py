#!/usr/bin/env python3
"""Compares a replacement file with the original it replaces, for the clean-room review in
docs/plans/graftwood-apache-relicensing.md.

usage: similarity.py ORIGINAL REPLACEMENT [--shingle N] [--max-share PERCENT] [--max-run TOKENS]

Both files are cut into tokens (words, numbers, and each punctuation mark; whitespace and the
text of comments and strings are kept, since they are expression too). It prints

  - the share of the replacement's N-token shingles (default 8) that also occur in the original,
  - the longest run of tokens the two have in common, and every common run of 25 tokens or more,
    with the line it starts at in each file.

It exits 1 when the share is above --max-share (default 20) or a common run is longer than
--max-run (default 40). A public signature, a derive list, or an import is necessarily alike in
two implementations of one interface, so a flag is a place to look, not a verdict: the reviewer
reads each flagged run and writes down what it is.
"""
import re
import sys

TOKEN = re.compile(r"[A-Za-z_][A-Za-z_0-9]*|[0-9][0-9_.xXa-fA-F]*|\S")


def tokens(text):
    out = []
    for number, line in enumerate(text.splitlines(), 1):
        for match in TOKEN.finditer(line):
            out.append((match.group(0), number))
    return out


def common_runs(a, b, floor=25):
    """Maximal runs of equal tokens, found with a suffix-style dynamic program over rows."""
    runs = []
    previous = [0] * (len(b) + 1)
    best = {}
    for i in range(1, len(a) + 1):
        current = [0] * (len(b) + 1)
        for j in range(1, len(b) + 1):
            if a[i - 1][0] == b[j - 1][0]:
                current[j] = previous[j - 1] + 1
                if current[j] >= floor:
                    best[(i - current[j], j - current[j])] = current[j]
        previous = current
    # keep only runs that are not inside a longer one
    keys = sorted(best, key=lambda key: -best[key])
    kept = []
    for (i, j) in keys:
        length = best[(i, j)]
        if not any(ki <= i and ki + best[(ki, kj)] >= i + length and kj - ki == j - i for (ki, kj) in kept):
            kept.append((i, j))
    for (i, j) in sorted(kept):
        runs.append((best[(i, j)], a[i][1], b[j][1]))
    return runs


def main(argv):
    args = argv[1:]
    options = {"--shingle": 8, "--max-share": 20.0, "--max-run": 40}
    paths = []
    while args:
        item = args.pop(0)
        if item in options:
            options[item] = type(options[item])(args.pop(0))
        else:
            paths.append(item)
    if len(paths) != 2:
        print(__doc__)
        return 2
    original = tokens(open(paths[0], encoding="utf-8", errors="replace").read())
    replacement = tokens(open(paths[1], encoding="utf-8", errors="replace").read())
    k = options["--shingle"]
    seen = {tuple(t for t, _ in original[i:i + k]) for i in range(max(0, len(original) - k + 1))}
    grams = [tuple(t for t, _ in replacement[i:i + k]) for i in range(max(0, len(replacement) - k + 1))]
    share = 100.0 * sum(1 for g in grams if g in seen) / len(grams) if grams else 0.0
    runs = common_runs(original, replacement)
    longest = max((r[0] for r in runs), default=0)
    print(f"tokens: original {len(original)}, replacement {len(replacement)}")
    print(f"shared {k}-token shingles: {share:.1f}% of the replacement")
    print(f"longest common run: {longest} tokens")
    for length, a_line, b_line in runs:
        print(f"  run of {length} tokens: original line {a_line}, replacement line {b_line}")
    flagged = share > options["--max-share"] or longest > options["--max-run"]
    print("FLAGGED" if flagged else "ok")
    return 1 if flagged else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
