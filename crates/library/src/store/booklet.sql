-- Positions apply only to the owner's verified occurrence. Role and printed
-- page association remain in artwork_edits and can be changed independently.
CREATE TABLE artwork_booklet_order(
    owner INTEGER NOT NULL REFERENCES artwork_owners ON DELETE CASCADE,
    path TEXT NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 4294967295),
    PRIMARY KEY(owner,path,digest)
) WITHOUT ROWID;

-- One cheap observation for the open application, including edits made by
-- another process. Owner-specific optimistic concurrency remains per binding.
CREATE TABLE artwork_publication(
    id INTEGER PRIMARY KEY CHECK(id=1),
    revision INTEGER NOT NULL
);
INSERT INTO artwork_publication VALUES(1,0);
