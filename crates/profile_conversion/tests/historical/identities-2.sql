CREATE TABLE identities(
    kind INTEGER NOT NULL,
    subject INTEGER NOT NULL,
    identity TEXT NOT NULL,
    image TEXT,
    PRIMARY KEY(kind, subject)
) WITHOUT ROWID;
CREATE INDEX identity_images ON identities(image) WHERE image IS NOT NULL;
-- Authored images this store owns, by file name in its image folder, with
-- the digest of their content. A reclaimed image is never referred to again.
CREATE TABLE images(
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL UNIQUE,
    digest TEXT NOT NULL,
    reclaimed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX image_digests ON images(digest) WHERE reclaimed = 0;
-- Workspace files whose earlier cover choices have been adopted.
CREATE TABLE adopted(source TEXT PRIMARY KEY) WITHOUT ROWID;
