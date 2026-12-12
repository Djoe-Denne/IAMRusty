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
