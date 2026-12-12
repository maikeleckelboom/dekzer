-- The library store: personal data (Favorites, ratings, playlists,
-- listening history, registered collections, authored identities and
-- artwork, cue points, booklet order), the index that personal data refers
-- to, and catalog_identity. Analysis lives in its own store and refers to
-- this one through catalog_identity and Track keys.

-- Registered music collections. Removing one never touches files on disk.
CREATE TABLE roots(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL,
    path_key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    generation INTEGER NOT NULL DEFAULT 0,
    added_at INTEGER NOT NULL,
    scanned_at INTEGER
) STRICT;

-- Physical files: audio sources (kind 0) and CUE sheets (kind 1). A row
-- keeps its last known location while the file is missing. `seen` is the
-- root generation that last found it; `tagged` is the modification time
-- whose tags the tracks hold. Identity evidence (volume, file_index, digest)
-- supports verified relocation.
CREATE TABLE files(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL,
    path_key TEXT UNIQUE,
    name TEXT NOT NULL,
    kind INTEGER NOT NULL,
    root_id INTEGER REFERENCES roots(id) ON DELETE SET NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    volume INTEGER,
    file_index INTEGER,
    digest INTEGER,
    tagged INTEGER,
    present INTEGER NOT NULL DEFAULT 1,
    seen INTEGER NOT NULL DEFAULT 0,
    sample INTEGER,
    verified_container BLOB CHECK(length(verified_container)=32),
    audio_scheme TEXT,
    verified_audio BLOB CHECK(length(verified_audio)=32)
) STRICT;
CREATE INDEX files_root ON files(root_id, present);
CREATE INDEX files_missing ON files(kind, size) WHERE present = 0;
CREATE INDEX files_detached_move ON files(kind, size) WHERE root_id IS NULL AND present = 1;
CREATE INDEX files_live_native_identity ON files(volume, file_index)
    WHERE present = 1 AND volume IS NOT NULL AND file_index IS NOT NULL;
-- An observed spelling is a provisional browsing identity. Confirmed artists can
-- share a name; only provisional buckets have a unique normalization key.
CREATE TABLE artists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provisional_key TEXT UNIQUE CHECK(provisional_key <> ''),
    name TEXT NOT NULL CHECK(trim(name) <> '')
) STRICT;

CREATE TABLE artist_aliases (
    id INTEGER PRIMARY KEY,
    artist INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK(trim(name) <> ''),
    key TEXT NOT NULL CHECK(key <> ''),
    UNIQUE(artist, name)
) STRICT;
CREATE INDEX artist_alias_key ON artist_aliases(key,artist);
CREATE VIRTUAL TABLE artist_names_fts USING fts5(name,content='artist_aliases',content_rowid='id');
CREATE TRIGGER artist_alias_insert AFTER INSERT ON artist_aliases BEGIN
    INSERT INTO artist_names_fts(rowid,name) VALUES(new.id,new.name);
END;
CREATE TRIGGER artist_alias_delete AFTER DELETE ON artist_aliases BEGIN
    INSERT INTO artist_names_fts(artist_names_fts,rowid,name) VALUES('delete',old.id,old.name);
END;
CREATE TRIGGER artist_alias_update AFTER UPDATE OF name ON artist_aliases BEGIN
    INSERT INTO artist_names_fts(artist_names_fts,rowid,name) VALUES('delete',old.id,old.name);
    INSERT INTO artist_names_fts(rowid,name) VALUES(new.id,new.name);
END;
CREATE TRIGGER artist_primary_name AFTER INSERT ON artists BEGIN
    INSERT INTO artist_aliases(artist,name,key) VALUES(new.id,new.name,coalesce(new.provisional_key,lower(new.name)));
END;

-- One explicit decision covers every use of a credited identity, including future
-- ingestion. A flat group has one browse destination. Removing a link restores
-- the original membership without touching observed names or personal Track IDs.
CREATE TABLE artist_links (
    source INTEGER PRIMARY KEY REFERENCES artists(id),
    target INTEGER NOT NULL REFERENCES artists(id),
    CHECK(source <> target)
) STRICT;
CREATE INDEX artist_links_target ON artist_links(target,source);
CREATE TRIGGER artist_links_flat BEFORE INSERT ON artist_links
WHEN EXISTS(SELECT 1 FROM artist_links WHERE source=new.target OR target=new.source)
BEGIN SELECT raise(ABORT,'Separate the credited names before regrouping them'); END;

CREATE VIEW artist_sources(artist,source) AS
    SELECT id,id FROM artists WHERE id NOT IN (SELECT source FROM artist_links)
    UNION ALL SELECT target,source FROM artist_links;

CREATE TABLE artist_credits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL CHECK(trim(name) <> ''),
    name_key TEXT NOT NULL CHECK(name_key <> ''),
    origin TEXT NOT NULL CHECK(origin IN ('literal','featured','tag_values','authored')),
    tag_values TEXT NOT NULL DEFAULT '' CHECK(tag_values='' OR (json_valid(tag_values) AND json_type(tag_values)='array'))
) STRICT;
CREATE UNIQUE INDEX observed_credit_name ON artist_credits(name,tag_values) WHERE origin <> 'authored';

CREATE TABLE artist_credit_members (
    credit INTEGER NOT NULL REFERENCES artist_credits(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK(position >= 0),
    artist INTEGER NOT NULL REFERENCES artists(id),
    credited_name TEXT NOT NULL CHECK(trim(credited_name) <> ''),
    join_phrase TEXT NOT NULL,
    PRIMARY KEY(credit,position)
) STRICT, WITHOUT ROWID;
CREATE INDEX artist_member_credits ON artist_credit_members(artist,credit);

-- Indexed discs: each authored CUE program, and each group of files sharing
-- a folder, album title and disc number. Files without an album title form
-- one loose disc per folder. A disc is a local grouping, not proof of a
-- physical medium. Rebuilt by scans; durable subjects use catalog owners.
CREATE TABLE discs(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    key TEXT NOT NULL UNIQUE,
    root_id INTEGER REFERENCES roots(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    album_artist_credit_id INTEGER REFERENCES artist_credits(id),
    is_release INTEGER NOT NULL DEFAULT 0,
    year INTEGER,
    folder TEXT NOT NULL,
    sort_key TEXT NOT NULL
) STRICT;
CREATE INDEX discs_root ON discs(root_id);
CREATE INDEX discs_tree_folder ON discs(root_id, substr(sort_key, 1, instr(sort_key, char(1)) - 1));
CREATE INDEX discs_album_artist_credit ON discs(album_artist_credit_id) WHERE album_artist_credit_id IS NOT NULL;
CREATE INDEX discs_releases ON discs(root_id) WHERE is_release = 1;

-- The authored grouping of indexed discs. Computed once per root scan by
-- the same release rules as physical browsing.
CREATE TABLE release_discs(
    disc_id INTEGER PRIMARY KEY REFERENCES discs(id) ON DELETE CASCADE,
    first_id INTEGER NOT NULL REFERENCES discs(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    number INTEGER NOT NULL,
    subtitle TEXT NOT NULL
) STRICT;
CREATE INDEX release_discs_order ON release_discs(first_id, number);

-- Tracks. Identity is (anchor, part): the audio file and part 0 for a whole
-- file; the CUE sheet and the chapter number, or its negation for the
-- pre-track audio before that chapter. A CUE slice spans [start_tick,
-- end_tick) in 1/75-second CUE ticks; a NULL end runs to the source's end.
-- Metadata columns are refreshed by every scan; the row outlives its file.
CREATE TABLE tracks(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    anchor INTEGER NOT NULL REFERENCES files(id),
    part INTEGER NOT NULL,
    source INTEGER NOT NULL REFERENCES files(id),
    start_tick INTEGER,
    end_tick INTEGER,
    root_id INTEGER REFERENCES roots(id) ON DELETE SET NULL,
    disc_id INTEGER REFERENCES discs(id) ON DELETE SET NULL,
    ordinal INTEGER NOT NULL DEFAULT 0,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    performer_credit_id INTEGER REFERENCES artist_credits(id),
    album_artist_credit_id INTEGER REFERENCES artist_credits(id),
    album TEXT NOT NULL,
    number INTEGER,
    disc_number INTEGER,
    year INTEGER,
    duration REAL,
    format TEXT NOT NULL,
    title_key TEXT NOT NULL,
    artist_key TEXT NOT NULL,
    album_key TEXT NOT NULL,
    search TEXT NOT NULL,
    present INTEGER NOT NULL DEFAULT 1,
    seen INTEGER NOT NULL DEFAULT 0,
    added_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX tracks_slice ON tracks(anchor, part, source, ifnull(start_tick,-1), ifnull(end_tick,-1));
CREATE INDEX tracks_root ON tracks(root_id, present);
CREATE INDEX tracks_disc ON tracks(disc_id, ordinal);
CREATE INDEX tracks_source ON tracks(source);
CREATE INDEX tracks_title ON tracks(title_key);
-- A decision applies only to this Track and source text. A retag can make
-- it dormant; rescanning never erases the owner's interpretation.
CREATE TABLE track_artist_edits (
    track INTEGER NOT NULL REFERENCES tracks(id),
    observed INTEGER NOT NULL REFERENCES artist_credits(id),
    credit INTEGER NOT NULL REFERENCES artist_credits(id),
    PRIMARY KEY(track,observed)
) STRICT, WITHOUT ROWID;

CREATE INDEX track_edits_authored ON track_artist_edits(credit);
CREATE INDEX tracks_album_performer ON tracks(album_artist_credit_id) WHERE present=1 AND root_id IS NOT NULL;
CREATE INDEX tracks_performer ON tracks(performer_credit_id,disc_id) WHERE present=1 AND root_id IS NOT NULL;

-- User-owned data. RESTRICT keeps every referenced track alive through
-- rescans, collection removal and cleanup.
CREATE TABLE likes(
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE RESTRICT,
    liked_at INTEGER NOT NULL
) STRICT;
CREATE TABLE ratings(
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE RESTRICT,
    stars INTEGER NOT NULL CHECK (stars BETWEEN 1 AND 5),
    rated_at INTEGER NOT NULL
) STRICT;
-- Non-owning references keep their identity while targets are unavailable.
CREATE TABLE personal_organization(
    id INTEGER PRIMARY KEY CHECK(id=1),
    arrangement TEXT NOT NULL CHECK(json_valid(arrangement))
) STRICT;
INSERT INTO personal_organization VALUES (1,'{}');

CREATE TABLE playlists(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    modified_at INTEGER NOT NULL
) STRICT;
CREATE TABLE playlist_entries(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE RESTRICT,
    position INTEGER NOT NULL,
    added_at INTEGER NOT NULL
) STRICT;
CREATE INDEX playlist_order ON playlist_entries(playlist_id, position);
CREATE INDEX playlist_tracks ON playlist_entries(track_id);

-- Track and catalog owner IDs are local to one catalog instance.
CREATE TABLE catalog_identity(
    id INTEGER PRIMARY KEY CHECK(id=1),
    instance BLOB NOT NULL CHECK(length(instance)=16)
) STRICT;
INSERT INTO catalog_identity VALUES(1, randomblob(16));

-- A catalog owner is the durable subject of a disc or complete release, used by
-- artwork choices and musical analysis. `disc` is its current binding: the
-- disc itself, or the first disc of the release. The owner ID persists across
-- a unique two-way match of its Track membership (catalog_owner_witnesses).
CREATE TABLE catalog_owners(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    root_id INTEGER REFERENCES roots(id) ON DELETE SET NULL,
    kind TEXT NOT NULL CHECK(kind IN ('release','disc')),
    disc INTEGER REFERENCES discs(id) ON DELETE SET NULL,
    generation INTEGER NOT NULL,
    edit INTEGER NOT NULL DEFAULT 0,
    conflict INTEGER NOT NULL DEFAULT 0 CHECK(conflict IN (0,1)),
    UNIQUE(root_id,kind,disc)
) STRICT;
CREATE TABLE catalog_owner_witnesses(
    owner INTEGER NOT NULL REFERENCES catalog_owners ON DELETE CASCADE,
    track INTEGER NOT NULL REFERENCES tracks ON DELETE CASCADE,
    PRIMARY KEY(owner,track)
) STRICT, WITHOUT ROWID;
CREATE INDEX catalog_owner_track_witness ON catalog_owner_witnesses(track,owner);

-- Occurrences are relative to the recognized release. A relocated edition
-- can resolve a pinned image only after its complete bytes match again.
CREATE TABLE artwork_edits(
    owner INTEGER NOT NULL REFERENCES catalog_owners ON DELETE CASCADE,
    path TEXT NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    role TEXT,
    chosen INTEGER NOT NULL CHECK(chosen IN (0,1)),
    CHECK(role IS NOT NULL OR chosen=1),
    PRIMARY KEY(owner,path,digest)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX one_primary_artwork ON artwork_edits(owner) WHERE chosen=1;

-- External-content indexes store tokens only. The catalog owns every identity and label.

CREATE VIRTUAL TABLE tracks_fts USING fts5(title, artist, album, content='tracks', content_rowid='id');
CREATE TRIGGER tracks_fts_insert AFTER INSERT ON tracks BEGIN
    INSERT INTO tracks_fts(rowid, title, artist, album) VALUES(new.id, new.title, new.artist, new.album);
END;
CREATE TRIGGER tracks_fts_delete AFTER DELETE ON tracks BEGIN
    INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album) VALUES('delete', old.id, old.title, old.artist, old.album);
END;
CREATE TRIGGER tracks_fts_update AFTER UPDATE OF title, artist, album ON tracks
WHEN old.title IS NOT new.title OR old.artist IS NOT new.artist OR old.album IS NOT new.album BEGIN
    INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album) VALUES('delete', old.id, old.title, old.artist, old.album);
    INSERT INTO tracks_fts(rowid, title, artist, album) VALUES(new.id, new.title, new.artist, new.album);
END;

CREATE VIRTUAL TABLE discs_fts USING fts5(title, folder, content='discs', content_rowid='id');
CREATE TRIGGER discs_fts_insert AFTER INSERT ON discs BEGIN
    INSERT INTO discs_fts(rowid, title, folder) VALUES(new.id, new.title, new.folder);
END;
CREATE TRIGGER discs_fts_delete AFTER DELETE ON discs BEGIN
    INSERT INTO discs_fts(discs_fts, rowid, title, folder) VALUES('delete', old.id, old.title, old.folder);
END;
CREATE TRIGGER discs_fts_update AFTER UPDATE OF title, folder ON discs
WHEN old.title IS NOT new.title OR old.folder IS NOT new.folder BEGIN
    INSERT INTO discs_fts(discs_fts, rowid, title, folder) VALUES('delete', old.id, old.title, old.folder);
    INSERT INTO discs_fts(rowid, title, folder) VALUES(new.id, new.title, new.folder);
END;

CREATE VIRTUAL TABLE playlists_fts USING fts5(name, content='playlists', content_rowid='id');
CREATE TRIGGER playlists_fts_insert AFTER INSERT ON playlists BEGIN
    INSERT INTO playlists_fts(rowid, name) VALUES(new.id, new.name);
END;
CREATE TRIGGER playlists_fts_delete AFTER DELETE ON playlists BEGIN
    INSERT INTO playlists_fts(playlists_fts, rowid, name) VALUES('delete', old.id, old.name);
END;
CREATE TRIGGER playlists_fts_update AFTER UPDATE OF name ON playlists
WHEN old.name IS NOT new.name BEGIN
    INSERT INTO playlists_fts(playlists_fts, rowid, name) VALUES('delete', old.id, old.name);
    INSERT INTO playlists_fts(rowid, name) VALUES(new.id, new.name);
END;

CREATE VIRTUAL TABLE roots_fts USING fts5(name, content='roots', content_rowid='id');
CREATE TRIGGER roots_fts_insert AFTER INSERT ON roots BEGIN
    INSERT INTO roots_fts(rowid, name) VALUES(new.id, new.name);
END;

CREATE TRIGGER roots_fts_delete AFTER DELETE ON roots BEGIN
    INSERT INTO roots_fts(roots_fts, rowid, name) VALUES('delete', old.id, old.name);
END;
CREATE TRIGGER roots_fts_update AFTER UPDATE OF name ON roots
WHEN old.name IS NOT new.name BEGIN
    INSERT INTO roots_fts(roots_fts, rowid, name) VALUES('delete', old.id, old.name);
    INSERT INTO roots_fts(rowid, name) VALUES(new.id, new.name);
END;

CREATE VIRTUAL TABLE tracks_terms USING fts5vocab(tracks_fts,'row');
CREATE VIRTUAL TABLE artist_names_terms USING fts5vocab(artist_names_fts,'row');
CREATE VIRTUAL TABLE discs_terms USING fts5vocab(discs_fts,'row');
CREATE VIRTUAL TABLE playlists_terms USING fts5vocab(playlists_fts,'row');
CREATE VIRTUAL TABLE roots_terms USING fts5vocab(roots_fts,'row');

-- Personal activity survives catalog detachment and source relocation. The
-- snapshot describes the Track as it was at the time of playback.
CREATE TABLE listening_occurrences (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    token TEXT NOT NULL UNIQUE,
    track_id INTEGER REFERENCES tracks(id) ON DELETE RESTRICT,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    artist_key TEXT,
    album TEXT NOT NULL,
    release_key TEXT,
    search TEXT NOT NULL DEFAULT '',
    snapshot TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    activity_at INTEGER NOT NULL,
    ended_at INTEGER,
    reason TEXT,
    credited_us INTEGER NOT NULL CHECK (credited_us > 0),
    qualified_at INTEGER,
    checkpoint INTEGER NOT NULL
) STRICT;
CREATE INDEX listening_history_order ON listening_occurrences(started_at, id);
CREATE INDEX listening_history_track ON listening_occurrences(track_id, qualified_at);
CREATE INDEX listening_history_qualified ON listening_occurrences(qualified_at)
    WHERE qualified_at IS NOT NULL;
CREATE INDEX listening_history_open ON listening_occurrences(id) WHERE ended_at IS NULL;

-- UTC minute bins are sparse and keep period queries independent of an
-- occurrence's start time. The timestamp denotes the start of the bin.
CREATE TABLE listening_minutes (
    occurrence_id INTEGER NOT NULL REFERENCES listening_occurrences(id) ON DELETE CASCADE,
    minute INTEGER NOT NULL,
    credited_us INTEGER NOT NULL CHECK (credited_us > 0),
    PRIMARY KEY (occurrence_id, minute)
) STRICT, WITHOUT ROWID;
CREATE INDEX listening_minutes_period ON listening_minutes(minute, credited_us);

-- Transactional projection for music tables and smart-library predicates.
CREATE TABLE listening_totals (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    credited_us INTEGER NOT NULL,
    plays INTEGER NOT NULL,
    last_played INTEGER
) STRICT;
CREATE INDEX recently_played ON listening_totals(last_played DESC, track_id)
    WHERE last_played IS NOT NULL;

-- All-time rankings use one row per artist/release spelling. Dated rankings
-- continue to use each occurrence's metadata and activity bins.
CREATE TABLE listening_groups (
    kind INTEGER NOT NULL,
    key TEXT NOT NULL,
    label TEXT NOT NULL,
    plays INTEGER NOT NULL,
    credited_us INTEGER NOT NULL,
    PRIMARY KEY(kind, key, label)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER listening_group_insert AFTER INSERT ON listening_occurrences
BEGIN
    INSERT INTO listening_groups
    SELECT kind,key,label,new.qualified_at IS NOT NULL,new.credited_us FROM (
        SELECT 0 AS kind, new.artist_key AS key, new.artist AS label
        UNION ALL SELECT 1, new.release_key, new.album
    ) WHERE key IS NOT NULL
    ON CONFLICT DO UPDATE SET plays = plays + excluded.plays,
        credited_us = credited_us + excluded.credited_us;
END;

CREATE TRIGGER listening_group_update AFTER UPDATE OF credited_us, qualified_at ON listening_occurrences
BEGIN
    UPDATE listening_groups SET credited_us = credited_us + new.credited_us - old.credited_us,
        plays = plays + (new.qualified_at IS NOT NULL) - (old.qualified_at IS NOT NULL)
    WHERE (kind=0 AND key=new.artist_key AND label=new.artist)
       OR (kind=1 AND key=new.release_key AND label=new.album);
END;

CREATE TRIGGER listening_group_delete AFTER DELETE ON listening_occurrences
BEGIN
    UPDATE listening_groups SET credited_us = credited_us - old.credited_us,
        plays = plays - (old.qualified_at IS NOT NULL)
    WHERE (kind=0 AND key=old.artist_key AND label=old.artist)
       OR (kind=1 AND key=old.release_key AND label=old.album);
    DELETE FROM listening_groups
    WHERE credited_us = 0 AND ((kind=0 AND key=old.artist_key AND label=old.artist)
                           OR (kind=1 AND key=old.release_key AND label=old.album));
END;

CREATE TRIGGER listening_total_insert AFTER INSERT ON listening_occurrences
WHEN new.track_id IS NOT NULL
BEGIN
    INSERT INTO listening_totals VALUES
        (new.track_id, new.credited_us, new.qualified_at IS NOT NULL, new.qualified_at)
    ON CONFLICT(track_id) DO UPDATE SET
        credited_us = credited_us + excluded.credited_us,
        plays = plays + excluded.plays,
        last_played = coalesce(max(last_played, excluded.last_played), last_played, excluded.last_played);
END;

CREATE TRIGGER listening_total_update AFTER UPDATE OF credited_us, qualified_at ON listening_occurrences
WHEN new.track_id IS NOT NULL
BEGIN
    UPDATE listening_totals SET
        credited_us = credited_us + new.credited_us - old.credited_us,
        plays = plays + (new.qualified_at IS NOT NULL) - (old.qualified_at IS NOT NULL),
        last_played = coalesce(max(last_played, new.qualified_at), last_played, new.qualified_at)
    WHERE track_id = new.track_id;
END;

CREATE TRIGGER listening_total_delete AFTER DELETE ON listening_occurrences
WHEN old.track_id IS NOT NULL
BEGIN
    UPDATE listening_totals SET
        credited_us = credited_us - old.credited_us,
        plays = plays - (old.qualified_at IS NOT NULL),
        last_played = CASE WHEN last_played = old.qualified_at THEN (
            SELECT max(qualified_at) FROM listening_occurrences WHERE track_id = old.track_id
        ) ELSE last_played END
    WHERE track_id = old.track_id;
    DELETE FROM listening_totals WHERE track_id = old.track_id AND credited_us = 0;
END;

-- Established by the same authored-disc rules as collection navigation.
-- The release ID is the original first disc's ID, even if its album row is
-- replaced by a later tag edit or folder move.
CREATE TABLE listening_release_evidence (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    release_id INTEGER NOT NULL,
    title TEXT NOT NULL
) STRICT;


CREATE TRIGGER listening_release_rekey AFTER UPDATE OF release_key ON listening_occurrences
WHEN old.release_key IS NOT new.release_key
BEGIN
    UPDATE listening_groups SET credited_us = credited_us - old.credited_us,
        plays = plays - (old.qualified_at IS NOT NULL)
    WHERE kind=1 AND key=old.release_key AND label=old.album;
    DELETE FROM listening_groups
    WHERE kind=1 AND key=old.release_key AND label=old.album AND credited_us=0;
    INSERT INTO listening_groups
    SELECT 1,new.release_key,new.album,new.qualified_at IS NOT NULL,new.credited_us
    WHERE new.release_key IS NOT NULL
    ON CONFLICT DO UPDATE SET plays = plays + excluded.plays,
        credited_us = credited_us + excluded.credited_us;
END;

-- Positions are absolute sample frames on the selected, trimmed source stream.
-- The Track is authoritative even when another Track uses identical audio.
CREATE TABLE musical_markers(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE RESTRICT,
    audio_scheme TEXT NOT NULL,
    audio_digest BLOB NOT NULL CHECK(length(audio_digest)=32),
    stream_id INTEGER NOT NULL CHECK(stream_id >= 0),
    sample_rate INTEGER NOT NULL CHECK(sample_rate > 0),
    source_frames INTEGER NOT NULL CHECK(source_frames > 0),
    first_frame INTEGER NOT NULL CHECK(first_frame >= 0),
    end_frame INTEGER NOT NULL CHECK(end_frame <= source_frames),
    frame INTEGER NOT NULL CHECK(frame >= first_frame AND frame < end_frame),
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
    color INTEGER NOT NULL CHECK(color BETWEEN 0 AND 16777215),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0)
) STRICT;
CREATE INDEX musical_markers_track ON musical_markers(track_id, frame, id);

-- A source change suspends a correction. Keep the prior interpretation
-- available if that exact recording and interval return.
CREATE TABLE musical_corrections(
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE RESTRICT,
    binding BLOB NOT NULL CHECK(length(binding)=32),
    interpretation TEXT NOT NULL CHECK(
        json_valid(interpretation) AND json_array_length(interpretation, '$.stream') IS 3
    ),
    PRIMARY KEY(track_id,binding)
) STRICT, WITHOUT ROWID;

-- Positions apply only to the owner's verified occurrence. Role and printed
-- page association remain in artwork_edits and can be changed independently.
CREATE TABLE artwork_booklet_order(
    owner INTEGER NOT NULL REFERENCES catalog_owners ON DELETE CASCADE,
    path TEXT NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 4294967295),
    PRIMARY KEY(owner,path,digest)
) STRICT, WITHOUT ROWID;

-- One cheap observation for the open application, including edits made by
-- another process. Owner-specific optimistic concurrency remains per binding.
CREATE TABLE artwork_publication(
    id INTEGER PRIMARY KEY CHECK(id=1),
    revision INTEGER NOT NULL
) STRICT;
INSERT INTO artwork_publication VALUES(1,0);

-- Authored images, by file name in Library/Artwork/ relative to the
-- profile, with the digest of their content. A reclaimed image is never
-- referred to again, and an image is reclaimed only once nothing refers
-- to it.
CREATE TABLE images(
    id INTEGER PRIMARY KEY,
    file TEXT NOT NULL UNIQUE,
    digest TEXT NOT NULL,
    reclaimed INTEGER NOT NULL DEFAULT 0 CHECK(reclaimed IN (0, 1))
) STRICT;
CREATE INDEX image_digests ON images(digest) WHERE reclaimed = 0;

-- Authored identities of playlists (kind 0) and registered collections
-- (kind 1): a symbol and tint, or an authored image. Subjects are pruned
-- with the playlist or collection they describe.
CREATE TABLE identities(
    kind INTEGER NOT NULL CHECK(kind IN (0, 1)),
    subject INTEGER NOT NULL,
    identity TEXT NOT NULL CHECK(json_valid(identity)),
    image TEXT REFERENCES images(file),
    PRIMARY KEY(kind, subject)
) STRICT, WITHOUT ROWID;
CREATE INDEX identity_images ON identities(image) WHERE image IS NOT NULL;

CREATE TRIGGER identity_image_insert BEFORE INSERT ON identities
WHEN NEW.image IS NOT NULL
    AND EXISTS(SELECT 1 FROM images WHERE file = NEW.image AND reclaimed = 1)
BEGIN
    SELECT RAISE(ABORT, 'A reclaimed image is never referred to again');
END;
CREATE TRIGGER identity_image_update BEFORE UPDATE OF image ON identities
WHEN NEW.image IS NOT NULL
    AND EXISTS(SELECT 1 FROM images WHERE file = NEW.image AND reclaimed = 1)
BEGIN
    SELECT RAISE(ABORT, 'A reclaimed image is never referred to again');
END;
CREATE TRIGGER image_reclaim BEFORE UPDATE OF reclaimed ON images
WHEN NEW.reclaimed IS NOT OLD.reclaimed
    AND (OLD.reclaimed = 1 OR EXISTS(SELECT 1 FROM identities WHERE image = OLD.file))
BEGIN
    SELECT RAISE(ABORT, 'Only an unreferenced image is reclaimed, and only once');
END;
