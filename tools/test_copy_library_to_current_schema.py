"""Verify that a separate schema-9 trial preserves the listener's existing state."""
from contextlib import closing
from pathlib import Path
import sqlite3
import tempfile
import unittest

from copy_library_to_current_schema import SCHEMA_DIR, copy_profile


class ProfileCopy(unittest.TestCase):
    def test_preserves_schema_eight_library_journal_and_settings(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "source"
            source.mkdir()
            library = source / "library.sqlite3"
            with closing(sqlite3.connect(library)) as db:
                for name in ("library.sql", "release-artwork.sql", "catalog-search.sql", "listening-history.sql"):
                    db.executescript((SCHEMA_DIR / name).read_text(encoding="utf-8"))
                db.executescript("""
                    PRAGMA user_version=8;
                    INSERT INTO playlists VALUES(12,'Night',3,4);
                    INSERT INTO artwork_owners(id,kind,generation) VALUES(2,'release',4);
                    INSERT INTO artwork_edits VALUES(2,'scans/front.png',zeroblob(32),NULL,1);
                """)
                catalog = db.execute("SELECT instance FROM catalog_identity").fetchone()[0]
            journal = source / "analysis.sqlite3"
            with closing(sqlite3.connect(journal)) as db:
                schema = Path(__file__).resolve().parents[1] / "crates/analysis/src/schema.sql"
                db.executescript(schema.read_text(encoding="utf-8"))
                db.executescript("""
                    PRAGMA user_version=3;
                    PRAGMA application_id=1145782606;
                    INSERT INTO jobs(id,key,source,spec,engine,producer)
                        VALUES(7,X'01',X'02','{}','preview','producer');
                    INSERT INTO artifacts VALUES(1,7,3,zeroblob(32),X'010203');
                """)
                db.execute("INSERT INTO requests(id,token,catalog,product,snapshot_millis) VALUES(1,'saved',?,3,0)", [catalog])
                db.execute("INSERT INTO members(request,recording,job) VALUES(1,12,7)")
                db.commit()
            config = source / "Custom"
            config.mkdir()
            (config / "operator.json").write_bytes(b"custom")
            (source / "analysis-settings.json").write_bytes(b'{"limits":{"chapter_window":2}}')
            original = {p.relative_to(source): p.read_bytes() for p in source.rglob("*") if p.is_file()}
            trial = root / "trial"
            copy_profile(source, trial)
            self.assertEqual(original, {p.relative_to(source): p.read_bytes() for p in source.rglob("*") if p.is_file()})
            for name in ("Custom/operator.json", "analysis-settings.json"):
                self.assertEqual((trial / name).read_bytes(), (source / name).read_bytes())
            with closing(sqlite3.connect(trial / library.name)) as db:
                self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (9,))
                self.assertEqual(db.execute("SELECT instance FROM catalog_identity").fetchone(), (catalog,))
                self.assertEqual(db.execute("SELECT * FROM playlists").fetchall(), [(12, "Night", 3, 4)])
                self.assertEqual(db.execute("SELECT path,chosen FROM artwork_edits").fetchall(), [("scans/front.png", 1)])
                for table in ("musical_markers", "artwork_booklet_order"):
                    self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone(), (0,))
            with closing(sqlite3.connect(journal)) as old, closing(sqlite3.connect(trial / journal.name)) as copied:
                self.assertEqual(list(old.iterdump()), list(copied.iterdump()))
            # A failed analysis copy never publishes an incomplete trial.
            with closing(sqlite3.connect(journal)) as db:
                db.execute("PRAGMA user_version=2")
            invalid = root / "invalid"
            with self.assertRaisesRegex(ValueError, "analysis journal"):
                copy_profile(source, invalid)
            self.assertFalse(invalid.exists())


if __name__ == "__main__":
    unittest.main()
