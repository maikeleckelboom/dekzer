"""A seeding or scenario selection that runs no test is not a pass."""
import unittest

from libtest import check_one, passed

ONE = "running 1 test\ntest seed ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 258 filtered out\n"
NONE = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 259 filtered out\n"


class ExactlyOne(unittest.TestCase):
    def test_one_passing_test_is_accepted(self):
        self.assertEqual(passed(ONE), 1)
        check_one(ONE, "seed", "test.exe")

    def test_an_empty_selection_is_rejected(self):
        with self.assertRaises(RuntimeError):
            check_one(NONE, "seed", "test.exe")

    def test_a_broad_selection_is_rejected(self):
        with self.assertRaises(RuntimeError):
            check_one(ONE + ONE, "seed", "test.exe")


if __name__ == "__main__":
    unittest.main()
