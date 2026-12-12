"""Check the declared feature graph and the shared dependency pins.

The feature graph is a lexical scan of the application crate. A feature is a
top-level module of `src/`. An edge `a -> b` exists when non-test code in
feature `a` names `crate::b`, or reaches `b` through `super`. Comments,
string, byte, raw and character literals are blanked by one pass over Rust's
lexical grammar before paths are read, so neither hides nor invents a path.
The scan does not see dependencies reached through values, macros generating
`$crate` paths, or procedural macros. Crate boundaries remain the stronger
guarantee.

The application crate must not name SQLite: the library and analysis crates
own every connection.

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
SQLITE = re.compile(r"\b(?:rusqlite|libsqlite3_sys)\b")
TEST_MODULE = re.compile(r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*mod\s+\w+\s*\{")


RAW_STRING = re.compile(r'(?:br|cr|r)(#*)"')
CHAR = re.compile(r"(?:\\(?:u\{[0-9a-fA-F_]*\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'", re.S)


def code_only(text: str) -> str:
    """`text` with every comment and literal replaced by spaces.

    Line breaks are kept, so positions keep their line. Handles nested block
    comments, escapes, byte and C strings, raw strings with any number of
    `#`, and tells character literals from lifetimes.
    """
    out, i, n = [], 0, len(text)

    def blank(start: int, end: int) -> None:
        out.append("".join(c if c == "\n" else " " for c in text[start:end]))

    def prefix(start: int) -> bool:
        """A literal prefix such as `b` or `r` starts here, not inside a name."""
        return start == 0 or not (text[start - 1].isalnum() or text[start - 1] == "_")

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = n if end < 0 else end
            blank(i, end)
            i = end
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c in "bcr" and prefix(i) and (raw := RAW_STRING.match(text, i)):
            close = '"' + raw.group(1)
            end = text.find(close, raw.end())
            end = n if end < 0 else end + len(close)
            blank(i, end)
            i = end
        elif c == '"' or (c in "bc" and text.startswith('"', i + 1) and prefix(i)):
            j = i + (1 if c == '"' else 2)
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            blank(i, j + 1)
            i = j + 1
        elif c == "'" or (c == "b" and text.startswith("'", i + 1) and prefix(i)):
            j = i + (1 if c == "'" else 2)
            if literal := CHAR.match(text, j):
                blank(i, literal.end())
                i = literal.end()
            else:  # a lifetime or label
                out.append(text[i:j])
                i = j
        else:
            out.append(c)
            i += 1
    return "".join(out)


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
    root = code_only((SOURCE / "lib.rs").read_text(encoding="utf-8"))
    return set(re.findall(r"#\[cfg\(test\)\]\s*mod\s+(\w+)\s*;", root))


def production_sources() -> list[tuple[Path, str]]:
    """Every non-test source file of the crate, as code without comments,
    literals or inline test modules."""
    files = []
    for file in sorted(SOURCE.rglob("*.rs")):
        if not is_test_file(file):
            files.append((file, strip_inline_tests(code_only(file.read_text(encoding="utf-8")))))
    return files


def scan() -> dict[str, set[str]]:
    excluded = test_only_features()
    features = {module_path(file)[0] for file in SOURCE.rglob("*.rs") if file.parent != SOURCE or file.name not in ROOT_FILES}
    features = {feature for feature in features if feature != "bin"} - excluded
    graph: dict[str, set[str]] = {feature: set() for feature in features}
    for file, text in production_sources():
        if file.name in ROOT_FILES and file.parent == SOURCE:
            continue
        here = module_path(file)
        if here[0] not in features:
            continue
        # A file's own module is `here`; `super` names its parent.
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


def declared_features() -> dict[str, set[str]]:
    features = tomllib.loads(DECLARATION.read_text(encoding="utf-8"))["features"]
    return {name: set(targets) for name, targets in features.items()}


def check_graph() -> list[str]:
    graph = scan()
    declared = declared_features()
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


def check_storage() -> list[str]:
    """The application never names SQLite; its stores own the connections."""
    return [
        f"{file.relative_to(ROOT).as_posix()}:{text.count(chr(10), 0, match.start()) + 1}: the application names SQLite; use the store's API"
        for file, text in production_sources()
        for match in SQLITE.finditer(text)
    ]


def check_musical_engine(packages: list[dict]) -> list[str]:
    """The independent PCM library cannot reach the host, a decoder or a second pool."""
    root = "musical-intelligence"
    graph = {}
    local = set()
    for package in packages:
        name = package["name"]
        if "source" not in package and name != root:
            local.add(name)
        graph.setdefault(name, set()).update(d.split()[0] for d in package.get("dependencies", []))
    if root not in graph:
        return [f"{root} missing from lockfile"]
    allowed = {"anyhow", "matrixmultiply", "realfft", "rubato", "safetensors", "serde", "serde_json", "sha2"}
    problems = [f"Review independent engine dependency {d}" for d in sorted(graph[root] - allowed)]
    seen, queue = set(), [root]
    while queue:
        name = queue.pop()
        if name in seen:
            continue
        seen.add(name)
        if name in local or name.startswith(("waveform-", "gpui", "symphonia", "rusqlite", "rayon", "thread-tree")):
            problems.append(f"{root} cannot depend on {name}")
        else:
            queue.extend(sorted(graph.get(name, [])))
    return problems


def check_pins() -> list[str]:
    problems = []
    lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    engine_url = "git+https://github.com/maikeleckelboom/waveform-native?"
    packages = tomllib.loads(lock)["package"]
    problems.extend(check_musical_engine(packages))
    revisions = {pkg["source"].rsplit("#", 1)[-1] for pkg in packages
                 if pkg.get("source", "").startswith(engine_url)}
    for crate in ("gpui-fast-windows", "gpui-fast-d3d11"):
        sources = [pkg.get("source", "") for pkg in packages if pkg["name"] == crate]
        if len(sources) != 1 or not sources[0].startswith(engine_url):
            problems.append(f"{crate} must resolve once from the Waveform Native Git revision")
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


def workspace_graph() -> dict[str, set[str]]:
    """Normal dependencies between workspace packages, including platform targets."""
    root = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    manifests = [root] + [
        tomllib.loads((ROOT / member / "Cargo.toml").read_text(encoding="utf-8"))
        for member in root["workspace"]["members"]
    ]
    names = {package["package"]["name"] for package in manifests}
    shared = root["workspace"]["dependencies"]
    graph = {}
    for package in manifests:
        dependencies = set()
        for table in [package, *package.get("target", {}).values()]:
            for alias in table.get("dependencies", {}):
                spec = shared[alias]
                name = spec.get("package", alias) if isinstance(spec, dict) else alias
                if name in names:
                    dependencies.add(name)
        graph[package["package"]["name"]] = dependencies
    return graph


def mermaid(graph: dict[str, set[str]]) -> str:
    lines = ["```mermaid", "flowchart LR"]
    for name in sorted(graph):
        node = name.replace("-", "_")
        lines.append(f'  {node}["{name}"]')
    for name, targets in sorted(graph.items()):
        if targets:
            nodes = " & ".join(target.replace("-", "_") for target in sorted(targets))
            lines.append(f'  {name.replace("-", "_")} --> {nodes}')
    return "\n".join([*lines, "```"])


def check_diagrams(write: bool) -> list[str]:
    path = ROOT / "docs" / "engineering" / "architecture.md"
    current = path.read_text(encoding="utf-8")
    updated = current
    for name, graph in (("crates", workspace_graph()), ("features", declared_features())):
        start, end = f"<!-- {name} -->", f"<!-- /{name} -->"
        if updated.count(start) != 1 or updated.count(end) != 1:
            return [f"{path.name}: missing or duplicate {name} diagram markers"]
        before, _, rest = updated.partition(start)
        _, _, after = rest.partition(end)
        updated = f"{before}{start}\n{mermaid(graph)}\n{end}{after}"
    if write:
        path.write_bytes(updated.encode("utf-8"))
    elif current != updated:
        return ["Refresh docs/engineering/architecture.md with --write-diagrams"]
    return []


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--print", action="store_true", help="print the current feature graph")
    parser.add_argument("--cycles", action="store_true", help="print the current feature cycles")
    parser.add_argument("--write-diagrams", action="store_true", help="refresh the Mermaid dependency graphs")
    args = parser.parse_args()
    if args.print:
        sys.stdout.write(render(scan()))
        return
    if args.cycles:
        for component in cycles(scan()):
            print(" ".join(component))
        return
    problems = check_graph() + check_storage() + check_pins()
    if not problems:
        problems = check_diagrams(args.write_diagrams)
    if problems:
        raise SystemExit("Architecture check failed\n" + "\n".join(problems))


if __name__ == "__main__":
    main()
