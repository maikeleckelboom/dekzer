-- Logical recording IDs are local to one catalog instance.
CREATE TABLE catalog_identity(
    id INTEGER PRIMARY KEY CHECK(id=1),
    instance BLOB NOT NULL CHECK(length(instance)=16)
);
INSERT INTO catalog_identity VALUES(1, randomblob(16));

-- Member and first-disc album IDs are current navigation bindings. The owner
-- ID persists across a unique two-way match of logical recording membership.
CREATE TABLE artwork_owners(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    root_id INTEGER REFERENCES roots(id) ON DELETE SET NULL,
    kind TEXT NOT NULL CHECK(kind IN ('release','disc')),
    album INTEGER REFERENCES albums(id) ON DELETE SET NULL,
    generation INTEGER NOT NULL,
    edit INTEGER NOT NULL DEFAULT 0,
    conflict INTEGER NOT NULL DEFAULT 0 CHECK(conflict IN (0,1)),
    UNIQUE(root_id,kind,album)
);
CREATE TABLE artwork_witnesses(
    owner INTEGER NOT NULL REFERENCES artwork_owners ON DELETE CASCADE,
    track INTEGER NOT NULL REFERENCES tracks ON DELETE CASCADE,
    PRIMARY KEY(owner,track)
) WITHOUT ROWID;
CREATE INDEX artwork_track_witness ON artwork_witnesses(track,owner);

-- Occurrences are relative to the recognized release. A relocated edition
-- can resolve a pinned image only after its complete bytes match again.
CREATE TABLE artwork_edits(
    owner INTEGER NOT NULL REFERENCES artwork_owners ON DELETE CASCADE,
    path TEXT NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    role TEXT,
    chosen INTEGER NOT NULL CHECK(chosen IN (0,1)),
    CHECK(role IS NOT NULL OR chosen=1),
    PRIMARY KEY(owner,path,digest)
) WITHOUT ROWID;
CREATE UNIQUE INDEX one_primary_artwork ON artwork_edits(owner) WHERE chosen=1;
