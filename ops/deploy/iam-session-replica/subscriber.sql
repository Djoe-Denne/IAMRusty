-- Run on a new, isolated subscriber database as its trusted schema owner.
-- iam_session_admission is a dedicated infrastructure-managed read-only login.
REVOKE CREATE ON SCHEMA public FROM PUBLIC;

CREATE TABLE public.iam_session_liveness_epochs (
    subject UUID PRIMARY KEY,
    auth_epoch TEXT NOT NULL
        CHECK (auth_epoch COLLATE "C" ~ '^(0|[1-9][0-9]{0,19})$'
            AND (length(auth_epoch) < 20
                OR auth_epoch COLLATE "C" <= '18446744073709551615'))
);

CREATE TABLE public.iam_session_liveness_checkpoints (
    challenge UUID PRIMARY KEY
);

CREATE TABLE public.iam_browser_session_admission (
    reference_hash TEXT PRIMARY KEY CHECK (length(reference_hash) = 64),
    issuer TEXT NOT NULL,
    user_id UUID NOT NULL,
    auth_epoch TEXT NOT NULL,
    public_jwk TEXT NOT NULL CHECK (octet_length(public_jwk) <= 2048),
    expires_at TIMESTAMPTZ NOT NULL,
    idle_expires_at TIMESTAMPTZ NOT NULL,
    terminated BOOLEAN NOT NULL,
    step_up_verified_at TIMESTAMPTZ
);

GRANT USAGE ON SCHEMA public TO iam_session_admission;
GRANT SELECT ON
    public.iam_session_liveness_epochs,
    public.iam_session_liveness_checkpoints,
    public.iam_browser_session_admission
TO iam_session_admission;
