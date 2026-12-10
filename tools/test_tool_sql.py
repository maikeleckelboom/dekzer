"""Journey fixtures and probes must match the current database baselines.

Tools write and read the library, analysis and cache databases directly.
Every constant SQL statement in tools/ is prepared against the current
schemas, so a renamed table or column fails here instead of during a
native journey.
"""
import ast
from contextlib import closing
import importlib.util
from pathlib import Path
import re
import sqlite3
import tempfile
import unittest

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
CALLS = {"execute", "executemany", "executescript", "rows"}


def schemas():
    databases = {}
    for name in ("library", "analysis"):
        db = sqlite3.connect(":memory:")
        for step in sorted((ROOT / f"crates/{name}/migrations").glob("*.sql")):
            db.executescript(step.read_text(encoding="utf-8"))
        databases[name] = db
    cache = sqlite3.connect(":memory:")
    source = (ROOT / "crates/library/src/cache.rs").read_text(encoding="utf-8")
    for table in re.findall(r"CREATE TABLE IF NOT EXISTS[^;]*;", source):
        cache.execute(table)
    databases["cache"] = cache
    return databases


def statements():
    for path in sorted(TOOLS.glob("*.py")):
        for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
            if not (isinstance(node, ast.Call) and node.args and isinstance(node.args[0], ast.Constant)
                    and isinstance(node.args[0].value, str)):
                continue
            func = node.func
            if (func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", "")) in CALLS:
                yield f"{path.name}:{node.lineno}", node.args[0].value


class ToolSql(unittest.TestCase):
    def test_every_statement_prepares_against_a_current_schema(self):
        databases = schemas()
        self.assertGreater(len(databases["cache"].execute("SELECT name FROM sqlite_schema").fetchall()), 0)
        found = 0
        for location, sql in statements():
            found += 1
            errors = []
            for name, db in databases.items():
                try:
                    db.execute("EXPLAIN " + sql)
                except sqlite3.ProgrammingError:
                    pass  # Prepared; only the placeholder bindings are missing.
                except sqlite3.OperationalError as error:
                    errors.append(f"{name}: {error}")
                    continue
                break
            else:
                self.fail(f"{location}: {'; '.join(errors)}")
        self.assertGreater(found, 50)

    @unittest.skipUnless(importlib.util.find_spec("PIL") and importlib.util.find_spec("numpy"),
                         "the journey module imports Pillow and NumPy")
    def test_detached_catalog_fixture_builds_on_the_library_baseline(self):
        from qualify_catalog_playback import detached_catalog
        with tempfile.TemporaryDirectory() as profile:
            profile = Path(profile)
            with closing(sqlite3.connect(profile / "dekzer-library.sqlite3")) as db:
                for step in sorted((ROOT / "crates/library/migrations").glob("*.sql")):
                    db.executescript(step.read_text(encoding="utf-8"))
            detached_catalog(profile, cardinality=3)
            with closing(sqlite3.connect(profile / "dekzer-library.sqlite3")) as db:
                credited = db.execute("""SELECT p.name, count(t.id) FROM artists p JOIN artist_credit_members m ON m.artist=p.id
                                         JOIN tracks t ON t.performer_credit_id=m.credit GROUP BY p.id ORDER BY p.provisional_key""").fetchall()
                releases = db.execute("SELECT count(*) FROM discs WHERE is_release = 1").fetchone()[0]
        self.assertEqual(credited, [(f"AA Artist {i:06}", 1) for i in range(1, 4)])
        self.assertEqual(releases, 3)


if __name__ == "__main__":
    unittest.main()
