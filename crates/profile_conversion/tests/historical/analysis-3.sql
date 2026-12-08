CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    key BLOB NOT NULL UNIQUE,
    computation BLOB CHECK(length(computation)=32),
    source BLOB NOT NULL,
    spec TEXT NOT NULL,
    engine TEXT NOT NULL,
    producer TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    obsolete INTEGER NOT NULL DEFAULT 0,
    attempt INTEGER NOT NULL DEFAULT 0,
    completed INTEGER NOT NULL DEFAULT 0,
    total INTEGER,
    detail TEXT
) STRICT;
CREATE INDEX jobs_by_state ON jobs(state,id);
CREATE INDEX jobs_by_source ON jobs(source, engine, state);
-- The job key names a recipe before its prerequisites exist. The computation
-- binds that recipe to the exact committed inputs before an adapter runs.
CREATE TABLE job_dependencies (
    job INTEGER NOT NULL REFERENCES jobs ON DELETE CASCADE,
    product INTEGER NOT NULL,
    prerequisite INTEGER NOT NULL REFERENCES jobs,
    digest BLOB CHECK(length(digest)=32),
    PRIMARY KEY (job, product),
    CHECK (job <> prerequisite)
) STRICT;
CREATE INDEX consumers_by_prerequisite ON job_dependencies(prerequisite,product);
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
    scope TEXT NOT NULL DEFAULT '"bound_members"',
    sealed INTEGER NOT NULL DEFAULT 1 CHECK(sealed IN (0,1)),
    generation INTEGER NOT NULL DEFAULT 1,
    resolution_error TEXT,
    snapshot_millis INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER)),
    control TEXT NOT NULL DEFAULT 'active',
    UNIQUE(catalog,token)
) STRICT;
CREATE TABLE members (
    request INTEGER NOT NULL REFERENCES requests ON DELETE CASCADE,
    recording INTEGER NOT NULL,
    canceled INTEGER NOT NULL DEFAULT 0,
    job INTEGER REFERENCES jobs,
    binding_state TEXT CHECK(binding_state IN ('unavailable','outdated','failed')),
    binding_detail TEXT,
    CHECK((job IS NULL) = (binding_state IS NOT NULL)),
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

-- An evicted prerequisite can be rebuilt under its original producer. Every
-- frozen consumer manifest must still identify the bytes about to be installed.
CREATE TRIGGER validate_rebuilt_input BEFORE INSERT ON artifacts
WHEN EXISTS(SELECT 1 FROM job_dependencies d WHERE d.prerequisite=new.job
    AND d.product=new.product AND d.digest<>new.digest)
BEGIN
    SELECT RAISE(ABORT,'Rebuilt prerequisite differs from the bound artifact');
END;
