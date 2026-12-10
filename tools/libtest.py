"""Run one named test from a Rust test executable and prove that it ran.

Journeys seed fixtures and drive scenarios through ignored tests in the
qualification test executable. A renamed or moved test makes `--exact`
select nothing, and libtest still exits 0, so a selection that runs
anything but exactly one passing test is an error here.
"""
import re
import subprocess

RESULT = re.compile(r"^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;", re.M)


def passed(output):
    """Tests libtest reports as passed in `output`, summed over every result line."""
    return sum(int(m.group(1)) for m in RESULT.finditer(output))


def check_one(output, name, where):
    count = passed(output)
    if count != 1:
        raise RuntimeError(f"{name}: expected exactly one passing test in {where}, libtest reported {count}")


def run_one(executable, name, *, env=None, timeout=None, nocapture=False):
    """Run ignored test `name` alone; return its combined output."""
    command = [str(executable), name, "--exact", "--ignored", *(["--nocapture"] if nocapture else [])]
    result = subprocess.run(command, env=env, timeout=timeout, capture_output=True, text=True,
                            encoding="utf-8", errors="replace")
    output = result.stdout + result.stderr
    if result.returncode:
        raise RuntimeError(f"{name} failed with exit status {result.returncode}:\n{output[-4000:]}")
    check_one(output, name, executable)
    return output
