CREATE TABLE IF NOT EXISTS work_connect_proofs (
    id text PRIMARY KEY,
    payload text,
    expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS work_connect_expiry ON work_connect_proofs (expires_at);

-- Empty until a trusted administrator-authority fence is available. The claim
-- writer can lock existing evidence, never issue or refresh it.
CREATE TABLE IF NOT EXISTS work_connect_claim_authority (
    organization_id uuid NOT NULL,
    principal bytea NOT NULL CHECK (octet_length(principal) = 32),
    fence bigint NOT NULL CHECK (fence >= 0),
    PRIMARY KEY (organization_id, principal)
);

-- Serialize even the first claim, independently of administrator or population.
CREATE TABLE IF NOT EXISTS work_connect_provisioning_organizations (
    organization_id uuid PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS work_connect_provisioning_bindings (
    organization_id uuid NOT NULL REFERENCES work_connect_provisioning_organizations,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL CHECK (epoch > 0),
    config_revision bigint NOT NULL CHECK (config_revision > 0),
    source_id uuid NOT NULL,
    source_kind text NOT NULL CHECK (source_kind IN ('ldap', 'ad', 'scim')),
    scope_fingerprint bytea NOT NULL CHECK (octet_length(scope_fingerprint) = 32),
    enabled boolean NOT NULL,
    reviewed_by bytea NOT NULL CHECK (octet_length(reviewed_by) = 32),
    authority_fence bigint NOT NULL CHECK (authority_fence >= 0),
    PRIMARY KEY (organization_id, population_id, epoch),
    UNIQUE (organization_id, config_revision)
);

-- Without proof of disjointness there is exactly one head per organization.
CREATE TABLE IF NOT EXISTS work_connect_provisioning_heads (
    organization_id uuid PRIMARY KEY,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    source_cursor bigint NOT NULL CHECK (source_cursor >= 0),
    directory_revision bigint NOT NULL CHECK (directory_revision >= 0),
    needs_cut boolean NOT NULL,
    pending_gap boolean NOT NULL DEFAULT false,
    FOREIGN KEY (organization_id, population_id, epoch)
        REFERENCES work_connect_provisioning_bindings (organization_id, population_id, epoch)
);

-- One immutable first-binding receipt. Later source changes never replace it.
CREATE TABLE IF NOT EXISTS work_connect_enrollments (
    organization_id uuid PRIMARY KEY REFERENCES work_connect_provisioning_heads,
    enrollment_id uuid NOT NULL UNIQUE,
    intent_fingerprint bytea NOT NULL CHECK (octet_length(intent_fingerprint)=32),
    login_connection uuid,
    login_issuer text,
    CHECK ((login_connection IS NULL) = (login_issuer IS NULL)),
    reviewer bytea NOT NULL CHECK (octet_length(reviewer)=32)
);

-- Claim permission is not permission to confirm a cut or lift a block.
CREATE TABLE IF NOT EXISTS work_connect_control_authority (
    organization_id uuid NOT NULL,
    principal bytea NOT NULL CHECK (octet_length(principal) = 32),
    action text NOT NULL CHECK (action IN ('confirm', 'recover')),
    fence bigint NOT NULL CHECK (fence >= 0),
    PRIMARY KEY (organization_id, principal, action)
);

-- A preview never authorizes a mutation. The reviewer, selected resource or
-- export and exact revision are immutable. A newer publication invalidates it.
CREATE TABLE IF NOT EXISTS work_connect_admin_reviews (
    organization_id uuid NOT NULL REFERENCES work_connect_enrollments,
    id uuid NOT NULL DEFAULT gen_random_uuid(),
    reviewer bytea NOT NULL CHECK (octet_length(reviewer)=32),
    revision bigint NOT NULL CHECK (revision > 0),
    target text NOT NULL,
    expires_at timestamptz NOT NULL DEFAULT clock_timestamp() + interval '5 minutes',
    applied bigint CHECK (applied = revision + 1),
    PRIMARY KEY (organization_id,id)
);
CREATE INDEX IF NOT EXISTS work_connect_pending_admin_reviews
    ON work_connect_admin_reviews (organization_id,reviewer) WHERE applied IS NULL;

-- A retired permit is a permanent tombstone. A delayed request cannot use it.
CREATE TABLE IF NOT EXISTS work_connect_admin_permits (
    organization_id uuid NOT NULL REFERENCES work_connect_enrollments,
    permit uuid NOT NULL,
    review_id uuid,
    PRIMARY KEY (organization_id,permit),
    FOREIGN KEY (organization_id,review_id) REFERENCES work_connect_admin_reviews
);

CREATE TABLE IF NOT EXISTS work_connect_stages (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    run uuid NOT NULL,
    complete boolean NOT NULL,
    proof text NOT NULL,
    snapshot text NOT NULL,
    PRIMARY KEY (organization_id, population_id, epoch, run, complete),
    FOREIGN KEY (organization_id, population_id, epoch) REFERENCES work_connect_provisioning_bindings
);

-- A manifest UUID cannot be reused in an organization after a cutover.
-- This does not reserve a source position. Only normal publication does.
CREATE TABLE IF NOT EXISTS work_connect_openldap_runs (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    run uuid NOT NULL,
    binding text NOT NULL,
    projection bytea NOT NULL CHECK (octet_length(projection) = 32),
    source_position bigint NOT NULL,
    base_cursor bigint NOT NULL CHECK (base_cursor >= 0),
    base_revision bigint NOT NULL CHECK (base_revision >= 0),
    base_needs_cut boolean NOT NULL,
    attempt uuid,
    lease_until timestamptz,
    outcome text,
    PRIMARY KEY (organization_id, run),
    FOREIGN KEY (organization_id, population_id, epoch) REFERENCES work_connect_provisioning_bindings,
    CHECK (source_position > base_cursor),
    CHECK ((attempt IS NULL) = (lease_until IS NULL)),
    CHECK (attempt IS NULL OR outcome IS NULL)
);
CREATE INDEX IF NOT EXISTS work_connect_openldap_live_lease
    ON work_connect_openldap_runs (organization_id, lease_until)
    WHERE attempt IS NOT NULL;

CREATE TABLE IF NOT EXISTS work_connect_receipts (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    source_position bigint NOT NULL CHECK (source_position > 0),
    receipt text NOT NULL,
    predecessor bigint CHECK (predecessor >= 0 AND predecessor < source_position),
    pending_delta text,
    CHECK ((predecessor IS NULL) = (pending_delta IS NULL)),
    PRIMARY KEY (organization_id, population_id, epoch, source_position),
    UNIQUE (organization_id, population_id, epoch, predecessor),
    FOREIGN KEY (organization_id, population_id, epoch) REFERENCES work_connect_provisioning_bindings
);

CREATE TABLE IF NOT EXISTS work_connect_operations (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    operation uuid NOT NULL,
    source_position bigint NOT NULL,
    PRIMARY KEY (organization_id, population_id, epoch, operation),
    FOREIGN KEY (organization_id, population_id, epoch, source_position) REFERENCES work_connect_receipts
);

-- Server-issued IDs and retry receipts share the directory writer transaction.
CREATE TABLE IF NOT EXISTS work_connect_scim_requests (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    operation uuid NOT NULL,
    request_hash text NOT NULL CHECK (length(request_hash) = 43),
    resource_id uuid NOT NULL,
    PRIMARY KEY (organization_id, population_id, epoch, operation),
    FOREIGN KEY (organization_id, population_id, epoch, operation)
        REFERENCES work_connect_operations
);

-- An administrator review is a candidate, not an authoritative source position.
CREATE TABLE IF NOT EXISTS work_connect_snapshot_reviews (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    candidate uuid NOT NULL,
    reviewed_revision bigint NOT NULL CHECK (reviewed_revision >= 0),
    source_position bigint NOT NULL CHECK (source_position > 0),
    receipt text NOT NULL,
    PRIMARY KEY (organization_id, population_id, epoch, candidate),
    UNIQUE (organization_id, population_id, epoch, source_position, reviewed_revision),
    FOREIGN KEY (organization_id, population_id, epoch) REFERENCES work_connect_provisioning_bindings
);
CREATE TABLE IF NOT EXISTS work_connect_snapshot_review_operations (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    operation uuid NOT NULL,
    candidate uuid NOT NULL,
    PRIMARY KEY (organization_id, population_id, epoch, operation),
    FOREIGN KEY (organization_id, population_id, epoch, candidate)
        REFERENCES work_connect_snapshot_reviews
);

CREATE TABLE IF NOT EXISTS work_connect_controls (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    action text NOT NULL CHECK (action IN ('confirm', 'recover')),
    control_id uuid NOT NULL,
    principal bytea NOT NULL CHECK (octet_length(principal) = 32),
    fence bigint NOT NULL,
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    report text NOT NULL,
    evidence text NOT NULL,
    PRIMARY KEY (organization_id, population_id, epoch, action, control_id),
    FOREIGN KEY (organization_id, population_id, epoch) REFERENCES work_connect_provisioning_bindings
);

-- No epoch or generation in the permanent resource namespace. Only trusted
-- association synchronization may populate the reference to qualified evidence.
CREATE TABLE IF NOT EXISTS work_connect_resources (
    organization_id uuid NOT NULL REFERENCES work_connect_provisioning_organizations,
    population_id uuid NOT NULL,
    source_id uuid NOT NULL,
    stable_key text NOT NULL,
    is_person boolean NOT NULL,
    resource_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    scim_id text UNIQUE,
    login_subject text,
    target_reference uuid,
    association_revision bigint CHECK (association_revision >= 0),
    confirmed boolean NOT NULL DEFAULT false,
    block text,
    CHECK ((target_reference IS NULL) = (association_revision IS NULL)),
    CHECK (NOT confirmed OR (is_person AND target_reference IS NOT NULL)),
    CHECK (is_person OR (block IS NULL AND target_reference IS NULL)),
    CHECK (login_subject IS NULL OR (is_person AND octet_length(login_subject)=43)),
    UNIQUE (organization_id,population_id,source_id,login_subject),
    UNIQUE (organization_id,population_id,source_id,target_reference),
    PRIMARY KEY (organization_id, population_id, source_id, stable_key)
);

-- A held change owns its provider IDs before any local resource exists.
-- Reservations survive publication, deletion and binding epoch changes.
CREATE TABLE IF NOT EXISTS work_connect_scim_owners (
    scim_id text PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES work_connect_provisioning_organizations,
    population_id uuid NOT NULL,
    source_id uuid NOT NULL,
    is_person boolean NOT NULL
);

CREATE TABLE IF NOT EXISTS work_connect_directory (
    organization_id uuid PRIMARY KEY REFERENCES work_connect_provisioning_heads,
    population_id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    directory text NOT NULL
);

-- Retain this publication journal after delivery: it is also withdrawal history.
CREATE TABLE IF NOT EXISTS work_connect_publication_intents (
    organization_id uuid NOT NULL,
    population_id uuid NOT NULL,
    epoch bigint NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    source_cursor bigint NOT NULL,
    report text NOT NULL,
    withdrawals text NOT NULL,
    lifted_key text,
    PRIMARY KEY (organization_id, population_id, revision),
    FOREIGN KEY (organization_id, population_id, epoch) REFERENCES work_connect_provisioning_bindings
);

-- Match the pinned RustyCog outbox migration; the WorkConnect lease protocol
-- owns its rows and must not run alongside the SDK outbox dispatcher.
CREATE TABLE IF NOT EXISTS rustycog_outbox_events (
    id uuid PRIMARY KEY,
    event_id uuid NOT NULL UNIQUE,
    event_type text NOT NULL,
    aggregate_id uuid NOT NULL,
    version integer NOT NULL,
    occurred_at timestamptz NOT NULL,
    payload_json jsonb NOT NULL,
    metadata_json jsonb NOT NULL,
    status text NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    locked_by text,
    locked_until timestamptz,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (event_type <> 'work_connect.directory_revision_published' OR version <> 1
           OR octet_length(payload_json::text) <= 1024)
);
CREATE INDEX IF NOT EXISTS idx_rustycog_outbox_events_claim
    ON rustycog_outbox_events (status, next_attempt_at, created_at);
CREATE INDEX IF NOT EXISTS idx_rustycog_outbox_events_aggregate
    ON rustycog_outbox_events (aggregate_id);
CREATE INDEX IF NOT EXISTS idx_work_connect_outbox_due
    ON rustycog_outbox_events (event_type, version, next_attempt_at, created_at, id)
    WHERE status IN ('pending', 'failed', 'publishing');
