CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    key BLOB NOT NULL UNIQUE,
    source BLOB NOT NULL,
    spec TEXT NOT NULL,
    engine TEXT NOT NULL,
    producer TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    attempt INTEGER NOT NULL DEFAULT 0,
    completed INTEGER NOT NULL DEFAULT 0,
    total INTEGER,
    detail TEXT
) STRICT;
CREATE INDEX jobs_by_source ON jobs(source, engine, state);
CREATE TABLE locations (
    source BLOB NOT NULL,
    path BLOB NOT NULL,
    container BLOB NOT NULL CHECK(length(container) = 32),
    PRIMARY KEY (source, path)
) STRICT;
CREATE INDEX locations_by_path ON locations(path,source);
CREATE TABLE requests (
    id INTEGER PRIMARY KEY,
    token TEXT NOT NULL,
    catalog BLOB NOT NULL CHECK(length(catalog)=16),
    product INTEGER NOT NULL,
    control TEXT NOT NULL DEFAULT 'active',
    UNIQUE(catalog,token)
) STRICT;
CREATE TABLE members (
    request INTEGER NOT NULL REFERENCES requests ON DELETE CASCADE,
    recording INTEGER NOT NULL,
    canceled INTEGER NOT NULL DEFAULT 0,
    job INTEGER NOT NULL REFERENCES jobs,
    PRIMARY KEY(request, recording)
) STRICT;
CREATE INDEX membership_by_job ON members(job, request);
CREATE TABLE artifacts (
    id INTEGER PRIMARY KEY,
    job INTEGER NOT NULL REFERENCES jobs,
    product INTEGER NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest) = 32),
    data BLOB NOT NULL,
    UNIQUE (job, product)
) STRICT;
CREATE TABLE stem_chunks (
    job INTEGER NOT NULL REFERENCES jobs ON DELETE CASCADE,
    first INTEGER NOT NULL,
    end INTEGER NOT NULL CHECK(end>first),
    digest BLOB NOT NULL CHECK(length(digest)=32),
    data BLOB NOT NULL,
    PRIMARY KEY (job, first)
) STRICT;
