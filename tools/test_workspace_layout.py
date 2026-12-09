"""Journey workspaces must write the layout version the shell restores."""
import re
import unittest
from pathlib import Path

from workspace_layout import LAYOUT_VERSION

TOOLS = Path(__file__).resolve().parent
SHELL = TOOLS.parent / "src" / "workspace" / "shell.rs"


class LayoutVersion(unittest.TestCase):
    def test_matches_the_shell(self):
        shell = re.search(r"const LAYOUT_VERSION: usize = (\d+);", SHELL.read_text(encoding="utf-8"))
        self.assertIsNotNone(shell)
        self.assertEqual(LAYOUT_VERSION, int(shell.group(1)))

    def test_journeys_do_not_hard_code_a_layout_version(self):
        literal = re.compile(r"layout\s*=\s*dict\(version=\d|\{\"version\": \d+, \"center\"|layout\"\]\s*=\s*dict\(version=\d")
        stale = [p.name for p in TOOLS.glob("*.py") if literal.search(p.read_text(encoding="utf-8"))]
        self.assertEqual(stale, [])


if __name__ == "__main__":
    unittest.main()
