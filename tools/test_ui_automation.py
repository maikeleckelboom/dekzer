"""A failed UI Automation query must raise, not read as an empty window."""
import ctypes
import sys
import unittest

from ui_automation import MISSING, MissingControl, QueryError, window_query


@unittest.skipUnless(sys.platform == "win32", "UI Automation is Windows-only")
class WindowQuery(unittest.TestCase):
    def setUp(self):
        self.desktop = ctypes.windll.user32.GetDesktopWindow()

    def test_a_query_that_finds_nothing_returns_no_lines(self):
        lines = window_query(self.desktop, r"""
$c = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $env:DEKZER_NAME)
foreach ($e in $root.FindAll([Windows.Automation.TreeScope]::Children, $c)) { $e.Current.Name }
""", DEKZER_NAME="dekzer: no such control")
        self.assertEqual(lines, [])

    def test_a_failure_after_output_still_raises(self):
        # Without stopping, PowerShell prints both lines around the error and exits 0.
        with self.assertRaises(QueryError) as failure:
            window_query(self.desktop, r"""
'before'
[void][IO.File]::ReadAllText('Z:\dekzer\no such file')
'after'
""")
        self.assertIn("no such file", str(failure.exception))

    def test_only_a_completed_lookup_reports_a_missing_control(self):
        with self.assertRaises(MissingControl):
            window_query(self.desktop, f"throw '{MISSING} Play'")
        with self.assertRaises(QueryError) as failure:
            window_query(0, "$root.Current.Name")
        self.assertNotIsInstance(failure.exception, MissingControl)
        # Journeys catch RuntimeError as a timeout; a broken query is never one.
        self.assertFalse(issubclass(QueryError, RuntimeError))

    def test_a_window_that_does_not_exist_raises(self):
        with self.assertRaises(QueryError) as failure:
            window_query(0, "$root.Current.Name")
        self.assertNotIn("Add-Type", str(failure.exception))


if __name__ == "__main__":
    unittest.main()
