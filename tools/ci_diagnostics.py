"""Summarize a Cargo log for hosted CI without echoing private source.

Trusted verification builds the private Waveform Native engine, whose
source can appear in compiler and test output. Only test identities,
locations in repository-owned files and diagnostic codes leave the runner.
Repository-owned files are the root package and the workspace members
listed in Cargo.toml, so a new crate is covered when it joins the workspace.

    python tools/ci_diagnostics.py tests <log>
    python tools/ci_diagnostics.py clippy <log>

Test summaries require at least one executed test. The calling step also
checks Cargo's status.
"""
import argparse
from pathlib import Path
import re
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
ROOT_PACKAGE = ("src", "tests", "examples", "benches", "build.rs")

CODES = re.compile(r"clippy::[a-z][a-z0-9_-]+|error\[E[0-9]{4}\]|LNK[0-9]{4}|os error [0-9]+|STATUS_[A-Z_]+")
FAILED_TEST = re.compile(r"^test ([A-Za-z0-9_:]+) \.\.\. FAILED\r?$")
TEST_RESULT = re.compile(r"^test result: (?:ok|FAILED)\. ([0-9]+) passed; ([0-9]+) failed; ([0-9]+) ignored;")
# A location rustc or the panic handler prints: `--> path:line:col` or
# `panicked at path:line:col`. The path is captured verbatim and accepted
# only when it is relative and inside a repository-owned package.
LOCATION = re.compile(r"(?:-->|panicked at) ([^\s:]+(?:\.rs)):([0-9]+):([0-9]+)")


def owned_prefixes(manifest=ROOT / "Cargo.toml"):
    members = tomllib.loads(manifest.read_text(encoding="utf-8"))["workspace"]["members"]
    return tuple(ROOT_PACKAGE) + tuple(member.rstrip("/") for member in members)


def owned(path, prefixes):
    path = path.replace("\\", "/")
    if path.startswith(("/", "../")) or ":" in path or "/../" in path:
        return False
    return any(path == prefix or path.startswith(prefix + "/") for prefix in prefixes)


def summarize(kind, log, prefixes):
    lines = log.splitlines()
    out = []
    failed = [m.group(1) for line in lines if (m := FAILED_TEST.match(line))]
    out += [f"Failed test: {name}" for name in failed]
    locations = []
    for line in lines:
        for m in LOCATION.finditer(line):
            if owned(m.group(1), prefixes):
                location = f"{m.group(1).replace(chr(92), '/')}:{m.group(2)}:{m.group(3)}"
                if location not in locations:
                    locations.append(location)
    out += [f"Location: {location}" for location in locations]
    out += sorted({m.group(0) for line in lines for m in CODES.finditer(line)})
    totals = [0, 0, 0]
    results = 0
    for line in lines:
        if m := TEST_RESULT.match(line):
            results += 1
            totals = [a + int(b) for a, b in zip(totals, m.groups())]
    if kind == "tests" and results:
        out.append(f"Tests passed: {totals[0]}, failed: {totals[1]}, ignored: {totals[2]} in {results} binaries")
    compiled = sum(1 for line in lines if line.lstrip().startswith("Compiling "))
    checked = sum(1 for line in lines if line.lstrip().startswith("Checking "))
    out.append(f"Cargo compiled {compiled} crates" + (f" and checked {checked}" if kind == "clippy" else ""))
    return out, kind != "tests" or totals[0] + totals[1] > 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("kind", choices=["tests", "clippy"])
    parser.add_argument("log", type=Path)
    args = parser.parse_args(argv)
    log = args.log.read_text(encoding="utf-8", errors="replace")
    lines, executed = summarize(args.kind, log, owned_prefixes())
    for line in lines:
        print(line)
    if not executed:
        print("Cargo reported no executed tests")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
