"""Measure Dekzer's development loop with fixed edits and commands.

    python tools/measure_dev_loop.py <output.json> [--only name,...] [--repeat N]

Each scenario first runs its command on the unedited source (the seed, so
dependencies and incremental state are warm), then changes one string
literal in the named file, runs the command again under the clock and
restores the file. Cargo's own `Finished` time and the units it compiled
are recorded beside wall time. Test scenarios time compilation and
execution separately. A run that executes tests must execute some: a focused
test runs with `--exact` and must run exactly one, so a renamed or filtered
test fails the measurement instead of timing nothing. Runs are serial;
close other builds first.

Update a scenario's file and needle when code moves, and record that in
the comparison: the edit stays the same string in the same function.
"""
from __future__ import annotations

import argparse
import json
import platform
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# name: (edited file, unique text ending in a string literal, commands).
SCENARIOS = {
    "no_change_check": (None, None, [["cargo", "check", "--locked"]]),
    "ui_edit_player": (
        "src/workspace/panels/preparation.rs", '"Reading…"',
        [["cargo", "build", "--locked", "--bin", "dekzer"]],
    ),
    "library_edit_focused_test": (
        "crates/library/src/store/worker.rs", '"The library is busy. Try the action again."',
        [["cargo", "test", "--locked", "-p", "library-core", "--lib", "--no-run"],
         ["cargo", "test", "--locked", "-p", "library-core", "--lib",
          "store::tests::identities_survive_rescans_sheet_edits_and_verified_moves", "--", "--exact"]],
    ),
    "audio_edit_focused_test": (
        "crates/audio/src/lib.rs", 'let busy = || anyhow::anyhow!("Playback controls are busy. Try the action again.")',
        [["cargo", "test", "--locked", "-p", "audio-core", "--lib", "--no-run"],
         ["cargo", "test", "--locked", "-p", "audio-core", "--lib",
          "tests::seek_bursts_coalesce_without_crossing_transport_actions", "--", "--exact"]],
    ),
    "ui_edit_release": (
        "src/workspace/panels/preparation.rs", '"Reading…"',
        [["cargo", "build", "--locked", "--release", "--bin", "dekzer"]],
    ),
    "workspace_suite": (
        None, None,
        [["cargo", "test", "--workspace", "--locked", "--no-run"],
         ["cargo", "test", "--workspace", "--locked"]],
    ),
}

FINISHED = re.compile(r"Finished `[^`]+` profile .* in (?:(\d+)m )?([\d.]+)s")


def run(command: list[str]) -> dict:
    start = time.perf_counter()
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    wall = time.perf_counter() - start
    output = result.stdout + result.stderr
    if result.returncode:
        sys.stderr.write(output[-4000:])
        raise SystemExit(f"{' '.join(command)} exited with {result.returncode}")
    finished = FINISHED.search(output)
    cargo = (int(finished.group(1) or 0) * 60 + float(finished.group(2))) if finished else None
    passed = sum(int(n) for n in re.findall(r"test result: ok\. (\d+) passed", output))
    if problem := unexpected_tests(command, passed):
        raise SystemExit(f"{' '.join(command)}: {problem}")
    return {
        "command": " ".join(command),
        "wall_s": round(wall, 2),
        "cargo_finished_s": cargo,
        "compiled": re.findall(r"^\s+Compiling (\S+)", output, re.M),
        "tests_passed": passed,
    }


def unexpected_tests(command: list[str], passed: int) -> str | None:
    """Why `passed` is not what `command` intends, if it is not."""
    if command[:2] != ["cargo", "test"] or "--no-run" in command:
        return None
    if "--exact" in command:
        return None if passed == 1 else f"expected exactly one test, ran {passed}"
    return None if passed else "ran no tests"


def edit(path: Path, needle: str) -> bytes:
    original = path.read_bytes()
    text = original.decode("utf-8")
    if text.count(needle) != 1:
        raise SystemExit(f"{path}: expected exactly one {needle}")
    quote = needle.rindex('"')
    path.write_bytes(text.replace(needle, needle[:quote] + " " + needle[quote:], 1).encode("utf-8"))
    return original


def scenario(name: str) -> dict:
    file, needle, commands = SCENARIOS[name]
    seed = [run(command) for command in commands]
    original = edit(ROOT / file, needle) if file else None
    try:
        measured = [run(command) for command in commands]
    finally:
        if original is not None:
            (ROOT / file).write_bytes(original)
    return {"edit": f"{file} {needle}" if file else None, "seed": seed, "measured": measured}


def environment() -> dict:
    def capture(command: list[str]) -> str:
        return subprocess.run(command, cwd=ROOT, capture_output=True, text=True).stdout.strip()

    cpu = capture(["powershell", "-NoProfile", "-Command", "(Get-CimInstance Win32_Processor).Name"])
    memory = capture(["powershell", "-NoProfile", "-Command",
                      "[math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)"])
    return {
        "revision": capture(["git", "rev-parse", "HEAD"]),
        "tree": capture(["git", "rev-parse", "HEAD^{tree}"]),
        "dirty": bool(capture(["git", "status", "--porcelain", "--untracked-files=no"])),
        "rustc": capture(["rustc", "-V"]),
        "platform": platform.platform(),
        "cpu": cpu,
        "memory_gib": memory,
        "logical_processors": __import__("os").cpu_count(),
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("output", type=Path)
    parser.add_argument("--only", help="comma-separated scenario names")
    parser.add_argument("--repeat", type=int, default=1)
    args = parser.parse_args()
    names = args.only.split(",") if args.only else list(SCENARIOS)
    report = {"environment": environment(), "scenarios": {}}
    for name in names:
        runs = []
        for _ in range(args.repeat):
            runs.append(scenario(name))
            print(name, [m["wall_s"] for m in runs[-1]["measured"]], flush=True)
        report["scenarios"][name] = runs
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
