"""Check the declared feature graph and the shared dependency pins.

The feature graph is a lexical scan of the application crate. A feature is a
top-level module of `src/`. An edge `a -> b` exists when non-test code in
feature `a` names `crate::b`, or reaches `b` through `super`. The scan does
not see dependencies reached through values, macros generating `$crate`
paths, or procedural macros. Crate boundaries remain the stronger guarantee.

`tools/architecture.toml` declares every allowed edge. The check fails on an
undeclared edge, on a declared edge that no longer exists, and on a cycle
among the declared edges, so features keep one direction. `--print` writes
the current graph in the declaration format.

The pin check requires one Waveform Native revision in `Cargo.lock`, the
same revision for the Windows presentation patch, and every dependency
declared once in `[workspace.dependencies]`.
"""
from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "src"
DECLARATION = Path(__file__).with_name("architecture.toml")
ROOT_FILES = {"main.rs", "lib.rs"}

PATH = re.compile(r"\b(crate|super(?:::super)*)::(\{|[a-z_][a-z0-9_]*)")
COMMENT = re.compile(r"//[^\n]*|/\*.*?\*/", re.S)
STRING = re.compile(r'r#*"(?:.|\n)*?"#*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'')
TEST_MODULE = re.compile(r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*mod\s+\w+\s*\{")


def module_path(file: Path) -> list[str]:
    parts = list(file.relative_to(SOURCE).with_suffix("").parts)
    if parts[-1] == "mod":
        parts.pop()
    return parts


def strip_inline_tests(text: str) -> str:
    """Remove `#[cfg(test)] mod name { ... }` bodies by brace matching."""
    while match := TEST_MODULE.search(text):
        depth, index = 1, match.end()
        while depth and index < len(text):
            depth += {"{": 1, "}": -1}.get(text[index], 0)
            index += 1
        text = text[: match.start()] + text[index:]
    return text


def is_test_file(file: Path) -> bool:
    return file.stem == "tests" or file.stem.endswith("_tests") or "tests" in file.relative_to(SOURCE).parts[:-1]


def group_at(text: str, start: int) -> str:
    """The balanced `{...}` use group that opens at `start`."""
    depth, index = 0, start
    while index < len(text):
        depth += {"{": 1, "}": -1}.get(text[index], 0)
        index += 1
        if not depth:
            break
    return text[start:index]


def first_names(group: str) -> set[str]:
    """Top-level names inside a `{a, b::c, d as e}` use group."""
    names, depth, token = set(), 0, ""
    for char in group[1:-1]:
        if char == "{":
            depth += 1
        elif char == "}":
            depth -= 1
        elif char == "," and depth == 0:
            names.add(token)
            token = ""
            continue
        token += char
    names.add(token)
    return {re.match(r"\s*([a-z_][a-z0-9_]*)", name).group(1) for name in names if re.match(r"\s*[a-z_]", name)}


def test_only_features() -> set[str]:
    """Top-level modules the crate root declares under `#[cfg(test)]`."""
    root = (SOURCE / "lib.rs").read_text(encoding="utf-8")
    return set(re.findall(r"#\[cfg\(test\)\]\s*mod\s+(\w+)\s*;", root))


def scan() -> dict[str, set[str]]:
    excluded = test_only_features()
    features = {module_path(file)[0] for file in SOURCE.rglob("*.rs") if file.parent != SOURCE or file.name not in ROOT_FILES}
    features = {feature for feature in features if feature != "bin"} - excluded
    graph: dict[str, set[str]] = {feature: set() for feature in features}
    for file in sorted(SOURCE.rglob("*.rs")):
        if file.name in ROOT_FILES and file.parent == SOURCE or is_test_file(file):
            continue
        here = module_path(file)
        if here[0] not in features:
            continue
        # A file's own module is `here`; `super` names its parent.
        text = strip_inline_tests(STRING.sub('""', COMMENT.sub("", file.read_text(encoding="utf-8"))))
        for match in PATH.finditer(text):
            anchor, target = match.groups()
            if target == "{":
                target = group_at(text, match.start(2))
            if anchor == "crate":
                base: list[str] = []
            else:
                base = here[: len(here) - anchor.count("super")]
                if base:
                    continue  # still inside the same top-level feature
            names = first_names(target) if target.startswith("{") else {target}
            for name in names:
                if name in features and name != here[0]:
                    graph[here[0]].add(name)
    return graph


def cycles(graph: dict[str, set[str]]) -> list[list[str]]:
    """Strongly connected components with more than one feature (Tarjan)."""
    index, low, stack, on_stack, result, counter = {}, {}, [], set(), [], [0]

    def visit(node: str) -> None:
        index[node] = low[node] = counter[0]
        counter[0] += 1
        stack.append(node)
        on_stack.add(node)
        for target in sorted(graph.get(node, ())):
            if target not in index:
                visit(target)
                low[node] = min(low[node], low[target])
            elif target in on_stack:
                low[node] = min(low[node], index[target])
        if low[node] == index[node]:
            component = []
            while True:
                member = stack.pop()
                on_stack.discard(member)
                component.append(member)
                if member == node:
                    break
            if len(component) > 1:
                result.append(sorted(component))

    sys.setrecursionlimit(10_000)
    for node in sorted(graph):
        if node not in index:
            visit(node)
    return sorted(result)


def render(graph: dict[str, set[str]]) -> str:
    lines = ["# Allowed dependencies between application features (tools/check_architecture.py).", "[features]"]
    for feature in sorted(graph):
        targets = ", ".join(f'"{target}"' for target in sorted(graph[feature]))
        lines.append(f"{feature} = [{targets}]")
    return "\n".join(lines) + "\n"


def check_graph() -> list[str]:
    graph = scan()
    declared = {name: set(targets) for name, targets in tomllib.loads(DECLARATION.read_text(encoding="utf-8"))["features"].items()}
    problems = []
    for feature in sorted(set(graph) | set(declared)):
        actual, allowed = graph.get(feature, set()), declared.get(feature, set())
        if feature not in graph:
            problems.append(f"{feature}: declared but not a feature of src/")
        if feature not in declared:
            problems.append(f"{feature}: undeclared feature")
        problems += [f"{feature} -> {target}: undeclared dependency" for target in sorted(actual - allowed)]
        if feature in graph:
            problems += [f"{feature} -> {target}: declared but unused; remove it" for target in sorted(allowed - actual)]
    problems += [f"declared features form a cycle: {' '.join(component)}" for component in cycles(declared)]
    return problems


def check_pins() -> list[str]:
    problems = []
    lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    revisions = set(re.findall(r'source = "git\+https://github\.com/maikeleckelboom/waveform-native\?[^#"]*#([0-9a-f]{40})"', lock))
    if len(revisions) != 1:
        problems.append(f"Cargo.lock has {len(revisions)} Waveform Native revisions: {sorted(revisions)}")
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    pins = {
        name: spec.get("rev")
        for section in (manifest.get("workspace", {}).get("dependencies", {}), manifest.get("patch", {}).get("crates-io", {}))
        for name, spec in section.items()
        if isinstance(spec, dict) and "waveform-native" in spec.get("git", "")
    }
    if set(pins.values()) != revisions:
        problems.append(f"Waveform Native manifest revisions {pins} differ from Cargo.lock {sorted(revisions)}")
    shared = set(manifest.get("workspace", {}).get("dependencies", {}))
    for path in sorted(ROOT.glob("crates/*/Cargo.toml")) + [ROOT / "Cargo.toml"]:
        member = tomllib.loads(path.read_text(encoding="utf-8"))
        tables = [member.get(kind, {}) for kind in ("dependencies", "dev-dependencies", "build-dependencies")]
        tables += [target.get(kind, {}) for target in member.get("target", {}).values() for kind in ("dependencies", "dev-dependencies", "build-dependencies")]
        for table in tables:
            for name, spec in table.items():
                if not (isinstance(spec, dict) and spec.get("workspace")):
                    problems.append(f"{path.relative_to(ROOT).as_posix()}: declare {name} once in [workspace.dependencies]")
                elif name not in shared:
                    problems.append(f"{path.relative_to(ROOT).as_posix()}: {name} is missing from [workspace.dependencies]")
    return problems


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--print", action="store_true", help="print the current feature graph")
    parser.add_argument("--cycles", action="store_true", help="print the current feature cycles")
    args = parser.parse_args()
    if args.print:
        sys.stdout.write(render(scan()))
        return
    if args.cycles:
        for component in cycles(scan()):
            print(" ".join(component))
        return
    problems = check_graph() + check_pins()
    if problems:
        raise SystemExit("Architecture check failed\n" + "\n".join(problems))


if __name__ == "__main__":
    main()
