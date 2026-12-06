-- Install on the subscriber cluster as the trusted ledger owner, in one transaction.
-- iam_session_replay is a separate, infrastructure-managed runtime login.
CREATE SCHEMA iam_browser_replay;
REVOKE ALL ON SCHEMA iam_browser_replay FROM PUBLIC;

CREATE TABLE iam_browser_replay.consumed (
    session_digest BYTEA NOT NULL CHECK (octet_length(session_digest) = 32),
    nonce_digest BYTEA NOT NULL CHECK (octet_length(nonce_digest) = 32),
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (session_digest, nonce_digest)
);
CREATE INDEX consumed_expiry ON iam_browser_replay.consumed (expires_at);
REVOKE ALL ON iam_browser_replay.consumed FROM PUBLIC;

CREATE FUNCTION iam_browser_replay.consume(BYTEA, BYTEA, TIMESTAMPTZ)
RETURNS BOOLEAN
LANGUAGE sql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $consume$
    WITH timing AS (
        SELECT clock_timestamp() AS checked_at
    ), inserted AS (
        INSERT INTO iam_browser_replay.consumed (session_digest, nonce_digest, expires_at)
        SELECT $1, $2, $3 FROM timing
        WHERE octet_length($1) = 32
          AND octet_length($2) = 32
          AND $3 > checked_at
          AND $3 <= checked_at + INTERVAL '60 seconds'
        ON CONFLICT (session_digest, nonce_digest) DO NOTHING
        RETURNING 1
    )
    SELECT EXISTS (SELECT 1 FROM inserted) AND $3 > clock_timestamp();
$consume$;

REVOKE ALL ON FUNCTION iam_browser_replay.consume(BYTEA, BYTEA, TIMESTAMPTZ) FROM PUBLIC;
GRANT USAGE ON SCHEMA iam_browser_replay TO iam_session_replay;
GRANT EXECUTE ON FUNCTION iam_browser_replay.consume(BYTEA, BYTEA, TIMESTAMPTZ)
    TO iam_session_replay;
