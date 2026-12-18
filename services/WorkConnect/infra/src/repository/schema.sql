CREATE TABLE IF NOT EXISTS work_connect_proofs (
    id text PRIMARY KEY,
    payload text,
    expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS work_connect_expiry ON work_connect_proofs (expires_at);
