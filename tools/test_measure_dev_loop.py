"""Regressions for the development-loop timing's test-count requirement."""
import importlib.util
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("measure_dev_loop", Path(__file__).with_name("measure_dev_loop.py"))
measure = importlib.util.module_from_spec(spec)
spec.loader.exec_module(measure)


def cargo(passed: int):
    output = f"running {passed} tests\ntest result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s\n"
    return patch.object(measure.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout=output, stderr=""))


class TestCounts(unittest.TestCase):
    def test_a_test_run_that_runs_nothing_fails(self):
        with cargo(0), self.assertRaises(SystemExit):
            measure.run(["cargo", "test", "--locked", "-p", "library-core", "--lib", "missing_filter"])

    def test_a_focused_test_runs_exactly_one(self):
        command = ["cargo", "test", "--locked", "-p", "library-core", "--lib", "store::tests::one", "--", "--exact"]
        with cargo(2), self.assertRaises(SystemExit):
            measure.run(command)
        with cargo(1):
            self.assertEqual(measure.run(command)["tests_passed"], 1)

    def test_builds_need_no_tests(self):
        with cargo(0):
            measure.run(["cargo", "test", "--workspace", "--locked", "--no-run"])
            measure.run(["cargo", "check", "--locked"])

    def test_every_focused_scenario_names_one_exact_test(self):
        for name, (_, _, commands) in measure.SCENARIOS.items():
            for command in commands:
                if command[:2] == ["cargo", "test"] and "--no-run" not in command and "--workspace" not in command:
                    self.assertIn("--exact", command, name)


if __name__ == "__main__":
    unittest.main()
