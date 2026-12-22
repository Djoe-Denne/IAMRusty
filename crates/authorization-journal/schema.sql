-- Installed separately in each service's own writer database. No foreign key
-- to a business object: a deletion must leave a replayable authorization fact.
CREATE TABLE authorization_stream (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    writer TEXT NOT NULL CHECK (writer IN ('hive', 'manifesto')),
    stream_id UUID NOT NULL DEFAULT gen_random_uuid(),
    last_cursor BIGINT NOT NULL DEFAULT 0 CHECK (last_cursor >= 0)
);

CREATE TABLE authorization_heads (
    root_id UUID PRIMARY KEY,
    committed BIGINT NOT NULL CHECK (committed > 0),
    projected BIGINT NOT NULL DEFAULT 0 CHECK (projected BETWEEN 0 AND committed)
);
CREATE INDEX authorization_unprojected ON authorization_heads(root_id)
    WHERE committed > projected;

CREATE TABLE authorization_journal (
    root_id UUID NOT NULL REFERENCES authorization_heads(root_id),
    generation BIGINT NOT NULL CHECK (generation > 0),
    mutation_id UUID NOT NULL UNIQUE,
    audience JSONB NOT NULL,
    payload JSONB NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (root_id, generation),
    CHECK (payload ? 'audience' AND payload->'audience' = audience),
    CHECK (jsonb_typeof(payload->'events') = 'array' AND jsonb_array_length(payload->'events') > 0)
);
CREATE INDEX authorization_audience_position
    ON authorization_journal (root_id, audience, generation DESC);

-- A transactional counter serializes only the final feed append. A sequence
-- can leave holes or commit out of order and is unsuitable for replay.
CREATE TABLE authorization_feed (
    cursor_id BIGINT PRIMARY KEY CHECK (cursor_id > 0),
    root_id UUID NOT NULL,
    generation BIGINT NOT NULL,
    projected BOOLEAN NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (root_id, generation) REFERENCES authorization_journal(root_id, generation),
    UNIQUE (root_id, generation, projected)
);
