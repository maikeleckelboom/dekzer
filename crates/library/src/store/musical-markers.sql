-- Positions are absolute sample frames on the selected, trimmed source stream.
-- The recording is authoritative even when another recording uses identical audio.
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
);
CREATE INDEX musical_markers_recording ON musical_markers(track_id, frame, id);
