"""Regressions for the feature-graph and storage scan of check_architecture."""
import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("check_architecture", Path(__file__).with_name("check_architecture.py"))
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


class Crate:
    """A temporary application crate with its own declaration."""

    def __init__(self, files: dict[str, str], declared: dict[str, list[str]]):
        self.dir = tempfile.TemporaryDirectory()
        root = Path(self.dir.name)
        for name, text in files.items():
            path = root / "src" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        declaration = root / "architecture.toml"
        lines = ["[features]"] + [f"{k} = [{', '.join(repr(v).replace(chr(39), chr(34)) for v in vs)}]" for k, vs in declared.items()]
        declaration.write_text("\n".join(lines) + "\n", encoding="utf-8")
        self.patch = patch.multiple(checker, ROOT=root, SOURCE=root / "src", DECLARATION=declaration)

    def __enter__(self):
        self.patch.start()
        return self

    def __exit__(self, *_):
        self.patch.stop()
        self.dir.cleanup()


LIB = "mod alpha;\nmod beta;\nmod gamma;\n"


class FeatureGraph(unittest.TestCase):
    def graph(self, alpha: str, beta: str = "", gamma: str = "", extra: dict[str, str] | None = None):
        files = {"lib.rs": LIB, "alpha.rs": alpha, "beta.rs": beta, "gamma.rs": gamma, **(extra or {})}
        with Crate(files, {"alpha": [], "beta": [], "gamma": []}):
            return {k: sorted(v) for k, v in checker.scan().items()}

    def test_a_direct_cycle_behind_a_url_is_reported(self):
        # The review's probe: `//` inside a string once hid the next line.
        files = {
            "lib.rs": "mod alpha; mod beta;\n",
            "alpha.rs": 'pub const URL: &str = "https://example.test";\npub fn run() { crate::beta::run(); }\npub const LABEL: &str = "x";\n',
            "beta.rs": "pub fn run() { crate::alpha::run(); }\n",
        }
        with Crate(files, {"alpha": [], "beta": ["alpha"]}):
            self.assertEqual(checker.check_graph(), ["alpha -> beta: undeclared dependency"])
        with Crate(files, {"alpha": ["beta"], "beta": ["alpha"]}):
            self.assertEqual(checker.check_graph(), ["declared features form a cycle: alpha beta"])

    def test_nested_use_groups_and_super_paths_are_edges(self):
        graph = self.graph(
            "use crate::{beta::{one, two::Three}, gamma as g};\nmod inner;\n",
            extra={"alpha/inner.rs": "fn f() { super::super::beta::run(); }\n"},
        )
        self.assertEqual(graph["alpha"], ["beta", "gamma"])

    def test_literals_and_comments_neither_hide_nor_invent_paths(self):
        alpha = "\n".join(
            [
                '// crate::beta::run();',
                '/* outer /* crate::beta::nested */ still a comment crate::gamma::x */',
                'const A: &str = "crate::beta::in_a_string \\" still crate::gamma::quoted";',
                'const B: &str = r#"crate::beta::raw "with quotes" inside"#;',
                "const C: &[u8] = br\"crate::gamma::bytes\";",
                "const D: char = '\"';",
                "const E: u8 = b'\\'';",
                "fn f<'a>(x: &'a str) -> &'a str { crate::beta::seen(); x }",
                "const F: char = '\\u{1F600}'; fn g() { crate::gamma::also_seen(); }",
            ]
        )
        self.assertEqual(self.graph(alpha)["alpha"], ["beta", "gamma"])
        self.assertEqual(self.graph("const S: &str = \"crate::beta::x\"; // crate::gamma::y\n")["alpha"], [])

    def test_test_code_is_not_an_edge(self):
        graph = self.graph(
            "#[cfg(test)]\nmod tests {\n    use crate::beta::thing;\n}\n",
            extra={"alpha/library_tests.rs": "use crate::gamma::thing;\n"},
        )
        self.assertEqual(graph["alpha"], [])

    def test_an_unused_declared_edge_is_reported(self):
        with Crate({"lib.rs": "mod alpha; mod beta;\n", "alpha.rs": "", "beta.rs": ""}, {"alpha": ["beta"], "beta": []}):
            self.assertEqual(checker.check_graph(), ["alpha -> beta: declared but unused; remove it"])


class Storage(unittest.TestCase):
    def test_the_application_never_names_sqlite(self):
        files = {
            "lib.rs": "mod alpha;\n",
            "alpha.rs": '// rusqlite is mentioned here\nconst S: &str = "rusqlite";\nfn f(c: &rusqlite::Connection) {}\n',
            "alpha/tests.rs": "use rusqlite::Connection;\n",
        }
        with Crate(files, {"alpha": []}):
            problems = checker.check_storage()
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("src/alpha.rs:3:", problems[0])


class MusicalBoundary(unittest.TestCase):
    def test_transitive_pool_and_host_are_rejected(self):
        packages = [
            dict(name="musical-intelligence", dependencies=["matrixmultiply", "serde"]),
            dict(name="matrixmultiply", source="registry", dependencies=["thread-tree 0.3.3"]),
            dict(name="serde", source="registry", dependencies=["media-core"]),
            dict(name="media-core"),
        ]
        self.assertEqual(len(checker.check_musical_engine(packages)), 2)
        packages[1]["dependencies"] = []
        packages[2]["dependencies"] = []
        self.assertFalse(checker.check_musical_engine(packages))


if __name__ == "__main__":
    unittest.main()
