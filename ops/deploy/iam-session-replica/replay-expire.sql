-- Run as the trusted ledger owner, not the admission or replay login.
-- Leave an extra minute after expiry; an unverified clock or history requires
-- invalidating the challenge generation before serving, independent of cleanup.
WITH expired AS (
    SELECT session_digest, nonce_digest
    FROM iam_browser_replay.consumed
    WHERE expires_at < statement_timestamp() - INTERVAL '60 seconds'
    ORDER BY expires_at
    LIMIT 256
    FOR UPDATE SKIP LOCKED
)
DELETE FROM iam_browser_replay.consumed AS entry
USING expired
WHERE entry.session_digest = expired.session_digest
  AND entry.nonce_digest = expired.nonce_digest;
