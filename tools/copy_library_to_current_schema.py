"""Copy a closed schema 6 or 8 profile into a separate schema 9 profile."""

import argparse
from contextlib import closing
from pathlib import Path
import shutil
import sqlite3
import stat
import tempfile


SCHEMA_DIR = Path(__file__).resolve().parents[1] / "crates/library/src/store"


def backup(source, destination):
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as reader:
        with closing(sqlite3.connect(destination)) as writer:
            reader.backup(writer)


def copy_library(source, destination):
    backup(source, destination)
    with closing(sqlite3.connect(destination)) as db:
        version = db.execute("PRAGMA user_version").fetchone()[0]
        if version not in (6, 8):
            raise ValueError("The source library must use schema 6 or 8")
        db.execute("PRAGMA foreign_keys = ON")
        additions = ["musical-markers.sql", "booklet.sql"]
        if version == 6:
            additions.insert(0, "release-artwork.sql")
        db.executescript("BEGIN;\n" + "\n".join(
            (SCHEMA_DIR / name).read_text(encoding="utf-8") for name in additions
        ))
        if version == 6:
            db.execute("ALTER TABLE files ADD COLUMN verified_container BLOB CHECK(length(verified_container)=32)")
            db.execute("ALTER TABLE files ADD COLUMN audio_scheme TEXT")
            db.execute("ALTER TABLE files ADD COLUMN verified_audio BLOB CHECK(length(verified_audio)=32)")
        db.execute("PRAGMA user_version = 9")
        if db.execute("PRAGMA foreign_key_check").fetchone():
            raise ValueError("A foreign key check failed in the converted library")
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError("An integrity check failed in the converted library")
        db.commit()
        return version


def copy_analysis(source, destination):
    backup(source, destination)
    with closing(sqlite3.connect(destination)) as db:
        if (db.execute("PRAGMA application_id").fetchone()[0] != 0x444B414E
                or db.execute("PRAGMA user_version").fetchone()[0] != 3):
            raise ValueError("The schema 8 profile has an incompatible analysis journal")
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError("The copied analysis journal failed its integrity check")
        if db.execute("PRAGMA foreign_key_check").fetchone():
            raise ValueError("A foreign key check failed in the copied analysis journal")


def copy_entry(source, destination):
    # Never traverse a directory junction into the listener's media archive.
    # Recreate named links as links and keep their targets for the trial review.
    attributes = getattr(source.lstat(), "st_file_attributes", 0)
    if source.is_symlink() or attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        destination.symlink_to(source.readlink(), target_is_directory=source.is_dir())
    elif source.is_dir():
        destination.mkdir()
        for item in source.iterdir():
            copy_entry(item, destination / item.name)
        shutil.copystat(source, destination)
    else:
        shutil.copy2(source, destination)


def copy_profile(source, destination):
    destination = destination.parent.resolve(strict=True) / destination.name
    if destination.exists() or destination.is_symlink() or destination.is_relative_to(source):
        raise ValueError("Choose a new destination outside the source profile")
    library = source / "library.sqlite3"
    if not library.is_file():
        raise ValueError("The source profile has no library.sqlite3")
    with tempfile.TemporaryDirectory(prefix="dekzer-library-copy-", dir=destination.parent) as temp:
        staging = Path(temp) / "profile"
        staging.mkdir()
        version = copy_library(library, staging / library.name)
        identities = source / "identities.sqlite3"
        if identities.is_file():
            backup(identities, staging / identities.name)
        analysis = source / "analysis.sqlite3"
        if version == 8 and analysis.is_file():
            copy_analysis(analysis, staging / analysis.name)
        managed = {"cache", "analysis.lock"}
        for db_name in (library.name, identities.name, analysis.name):
            managed.update(db_name + suffix for suffix in ("", "-wal", "-shm", "-journal"))
        for item in source.iterdir():
            if item.name.lower() in managed:
                continue
            copy_entry(item, staging / item.name)
        staging.rename(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        copy_profile(args.source.resolve(strict=True), args.destination.absolute())
    except (OSError, ValueError, sqlite3.Error) as error:
        parser.exit(1, f"{error}\n")
