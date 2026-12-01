"""Copy a closed schema 6 profile into a separate schema 8 profile."""

import argparse
from contextlib import closing
from pathlib import Path
import shutil
import sqlite3
import tempfile


ARTWORK_SCHEMA = Path(__file__).resolve().parents[1] / "src/store/release-artwork.sql"


def backup(source, destination):
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as reader:
        with closing(sqlite3.connect(destination)) as writer:
            reader.backup(writer)


def copy_library(source, destination):
    backup(source, destination)
    with closing(sqlite3.connect(destination)) as db:
        if db.execute("PRAGMA user_version").fetchone()[0] != 6:
            raise ValueError("The source library must use schema 6")
        db.execute("PRAGMA foreign_keys = ON")
        db.executescript("BEGIN;\n" + ARTWORK_SCHEMA.read_text(encoding="utf-8"))
        db.execute("ALTER TABLE files ADD COLUMN verified_container BLOB CHECK(length(verified_container)=32)")
        db.execute("ALTER TABLE files ADD COLUMN audio_scheme TEXT")
        db.execute("ALTER TABLE files ADD COLUMN verified_audio BLOB CHECK(length(verified_audio)=32)")
        db.execute("PRAGMA user_version = 8")
        if db.execute("PRAGMA foreign_key_check").fetchone():
            raise ValueError("A foreign key check failed in the converted library")
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError("An integrity check failed in the converted library")
        db.commit()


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
        copy_library(library, staging / library.name)
        identities = source / "identities.sqlite3"
        if identities.is_file():
            backup(identities, staging / identities.name)
        artwork = source / "Artwork"
        if artwork.is_dir():
            shutil.copytree(artwork, staging / artwork.name, symlinks=True)
        for name in ("workspace-v1.json", "artwork-conventions.json"):
            file = source / name
            if file.is_file():
                shutil.copyfile(file, staging / name)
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
