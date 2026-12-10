"""Hosted CI reports repository locations and codes, never private source."""
import unittest

from ci_diagnostics import owned_prefixes, summarize

PREFIXES = owned_prefixes()

FAILED_TESTS = r"""
   Compiling waveform-native v0.1.0 (C:\Users\runneradmin\AppData\Local\Temp\dekzer-cargo\git\checkouts\waveform-native-0f\7dfb4e2\crates\native)
   Compiling library-core v0.1.0 (D:\a\dekzer\dekzer\crates\library)
test store::tests::one ... ok
test store::tests::two ... FAILED
thread 'store::tests::two' panicked at crates\library\src\store\tests.rs:41:9:
assertion `left == right` failed: secret private message
thread 'engine' panicked at C:\Users\runneradmin\AppData\Local\Temp\dekzer-cargo\git\checkouts\waveform-native-0f\7dfb4e2\src\lib.rs:7:3:
private engine source text
test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 3 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.01s
"""

CLIPPY = r"""
    Checking audio-core v0.1.0 (D:\a\dekzer\dekzer\crates\audio)
error: this expression creates a reference which is immediately dereferenced
  --> crates\audio\src\engine.rs:12:5
   |
12 |     let private = &&value;
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rules/index.html#needless_borrow
   = note: `-D clippy::needless-borrow` implied by `-D warnings`
error[E0425]: cannot find value `x` in this scope
  --> src/browse/router.rs:3:1
error[E0599]: no method named `y`
  --> C:\Users\runneradmin\AppData\Local\Temp\dekzer-cargo\git\checkouts\waveform-native-0f\7dfb4e2\crates\core\src\lib.rs:9:9
  --> ..\waveform-native\src\lib.rs:1:1
"""


class Diagnostics(unittest.TestCase):
    def test_every_workspace_member_is_repository_owned(self):
        for member in PREFIXES:
            if member.startswith("crates/"):
                lines, _ = summarize("clippy", f"  --> {member}/src/lib.rs:1:2\n", PREFIXES)
                self.assertIn(f"Location: {member}/src/lib.rs:1:2", lines)

    def test_failed_tests_report_identity_location_and_totals_only(self):
        lines, executed = summarize("tests", FAILED_TESTS, PREFIXES)
        self.assertTrue(executed)
        self.assertEqual(lines, [
            "Failed test: store::tests::two",
            "Location: crates/library/src/store/tests.rs:41:9",
            "Tests passed: 4, failed: 1, ignored: 2 in 2 binaries",
            "Cargo compiled 2 crates",
        ])

    def test_clippy_reports_lints_codes_and_owned_locations(self):
        lines, _ = summarize("clippy", CLIPPY, PREFIXES)
        self.assertIn("Location: crates/audio/src/engine.rs:12:5", lines)
        self.assertIn("Location: src/browse/router.rs:3:1", lines)
        self.assertIn("clippy::needless-borrow", lines)
        self.assertIn("error[E0599]", lines)

    def test_private_paths_and_messages_never_leave_the_runner(self):
        tests, _ = summarize("tests", FAILED_TESTS, PREFIXES)
        clippy, _ = summarize("clippy", CLIPPY, PREFIXES)
        text = "\n".join(tests + clippy)
        for private in ("checkouts", "waveform-native", "private", "runneradmin", "C:", ".."):
            self.assertNotIn(private, text)

    def test_workspace_gate_requires_an_executed_test(self):
        for log in ("", "test result: ok. 0 passed; 0 failed; 3 ignored;"):
            self.assertFalse(summarize("tests", log, PREFIXES)[1])


if __name__ == "__main__":
    unittest.main()
