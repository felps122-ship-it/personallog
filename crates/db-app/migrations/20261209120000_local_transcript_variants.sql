-- Independent local transcriptions of the same retained session audio.
-- Kept outside canonical transcripts so summaries/exports never merge alternative runs.
CREATE TABLE IF NOT EXISTS local_transcript_variants (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL DEFAULT '' REFERENCES sessions(id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    provider TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    started_at_ms INTEGER NOT NULL DEFAULT 0,
    content_revision INTEGER NOT NULL DEFAULT 0,
    words_json TEXT NOT NULL DEFAULT '[]',
    speaker_hints_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT '',
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS local_transcript_variants_session ON local_transcript_variants(session_id);
