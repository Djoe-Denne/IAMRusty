"""Offline admission check for the isolated E3 one-worker transport schedule."""

from collections.abc import Mapping
from dataclasses import dataclass
from enum import Enum

from binaries import Refused, require, strict_json
from session_replica import OPENFGA_DATABASE, OpenFgaBacking


class TransportPhase(Enum):
    POSTGRES_BOOTSTRAP = "postgres-bootstrap"
    OPENFGA_MIGRATION = "openfga-migration"
    AUTHORITY_MIGRATION = "authority-migration"
    REPLICA_COPY = "replica-copy"
    DIRECT_MIGRATION = "direct-migration"
    NOMINAL = "nominal"
    DEGRADED = "degraded"


@dataclass(frozen=True)
class TransportIdentity:
    postgres_pod: str
    writer_oid: int | None
    authority_pod: str | None


@dataclass(frozen=True)
class OpenFgaRoleEvidence:
    postgres_pod: str
    role: str
    role_oid: int
    database: str
    database_oid: int
    connection_limit: int
    attributes: frozenset[str]
    memberships: tuple[int, ...]


@dataclass(frozen=True)
class PostgresLimits:
    wal_level: str
    max_connections: int
    superuser_reserved_connections: int
    max_wal_senders: int
    max_replication_slots: int
    max_logical_replication_workers: int
    max_sync_workers_per_subscription: int
    max_worker_processes: int


@dataclass(frozen=True)
class PostgresBudgetObservation:
    version: int
    writer_oid: int
    limits: PostgresLimits
    openfga: OpenFgaRoleEvidence


POSTGRES_BUDGET_SETTINGS = (
    "max_connections", "superuser_reserved_connections", "max_wal_senders", "max_replication_slots",
    "max_logical_replication_workers", "max_sync_workers_per_subscription", "max_worker_processes",
)


def parse_postgres_observation(raw, *, pod_uid, writer_oid, role) -> PostgresBudgetObservation:
    reason = "E2E_POSTGRES_BUDGET_OBSERVATION"
    require(len(raw) <= 4096, reason)
    try:
        snapshot = strict_json(raw)
    except Refused:
        raise Refused(reason) from None
    require(type(snapshot) is dict
            and snapshot.keys() == {"version", "in_recovery", "writer_oid", "limits", "openfga"}, reason)
    require(type(snapshot["version"]) is int and 150000 <= snapshot["version"] < 160000
            and snapshot["in_recovery"] is False
            and all(type(oid) is int and 0 < oid < 2**32 for oid in (snapshot["writer_oid"], writer_oid))
            and snapshot["writer_oid"] == writer_oid, reason)
    caps = snapshot["limits"]
    require(type(caps) is dict and caps.keys() == {"wal_level", *POSTGRES_BUDGET_SETTINGS}
            and caps["wal_level"] == "logical"
            and all(_count(caps[key]) for key in POSTGRES_BUDGET_SETTINGS)
            and caps["max_connections"] > caps["superuser_reserved_connections"], reason)
    receipt = snapshot["openfga"]
    require(type(receipt) is dict and receipt.keys() == {
        "role", "role_oid", "database", "database_oid", "connection_limit", "attributes", "memberships",
    }, reason)
    require(receipt["role"] == role and receipt["database"] == OPENFGA_DATABASE
            and all(type(receipt[key]) is int and 0 < receipt[key] < 2**32 for key in ("role_oid", "database_oid"))
            and _count(receipt["connection_limit"], minimum=1)
            and receipt["attributes"] == ["LOGIN"] and receipt["memberships"] == [], reason)
    evidence = OpenFgaRoleEvidence(
        pod_uid, role, receipt["role_oid"], OPENFGA_DATABASE, receipt["database_oid"],
        receipt["connection_limit"], frozenset(receipt["attributes"]), tuple(receipt["memberships"]),
    )
    return PostgresBudgetObservation(snapshot["version"], writer_oid, PostgresLimits(**caps), evidence)


@dataclass(frozen=True)
class ReplicationMargin:
    sender_reconnect: int
    spare_slots: int
    spare_logical_workers: int
    other_background_workers: int
    spare_worker_processes: int


# None denotes a cap that must come from explicit evidence, never a default.
COMMON = {
    "postgres-readiness": 1,
    "sql-observer": 1,
    "operator-headroom": None,
    "recovery-headroom": None,
}
OPENFGA = {"openfga": 30}
AUTHORITY = OPENFGA | {"authority-writer": 32, "authority-reserve": None, "worker-subscriber": 4}
SERVING = AUTHORITY | {"direct-writer": 32}
PHASE_OWNERS = {
    TransportPhase.POSTGRES_BOOTSTRAP: {},
    TransportPhase.OPENFGA_MIGRATION: {"openfga-migration": None},
    TransportPhase.AUTHORITY_MIGRATION: OPENFGA | {"iam-migration": 10},
    TransportPhase.REPLICA_COPY: AUTHORITY,
    TransportPhase.DIRECT_MIGRATION: AUTHORITY | {"iam-migration": 10},
    TransportPhase.NOMINAL: SERVING,
    TransportPhase.DEGRADED: SERVING | {"subscriber-lock": 1, "writer-lock": 1},
}


def _count(value, *, minimum=0):
    return type(value) is int and minimum <= value < 2**31


def _valid_identity(identity, serving, writer_exists):
    def present(value):
        return isinstance(value, str) and bool(value.strip())

    if not isinstance(identity, TransportIdentity):
        return False
    writer_ok = (type(identity.writer_oid) is int and 0 < identity.writer_oid < 2**32
                 if writer_exists else identity.writer_oid is None)
    return (present(identity.postgres_pod) and writer_ok
            and (present(identity.authority_pod) if serving else identity.authority_pod is None))


def check_transport_budget(
    phase: TransportPhase, *, reserve_cap: int, declared: Mapping[str, int], effective: Mapping[str, int],
    expected_identity: TransportIdentity, observed_identity: TransportIdentity,
    limits: PostgresLimits, margin: ReplicationMargin,
    openfga: OpenFgaBacking | None = None,
    expected_openfga: OpenFgaRoleEvidence | None = None,
    observed_openfga: OpenFgaRoleEvidence | None = None,
) -> None:
    """Refuse unless a phase fits. Inputs are attested caps and ownership, not sampled usage.

    ``effective`` must cover the projected phase, including bounded transient
    owners and explicit headroom. The caller must independently establish that
    there are no unaccounted owners, overlaps or replacement processes.
    """
    require(isinstance(phase, TransportPhase), "E2E_TRANSPORT_PHASE")
    require(_count(reserve_cap, minimum=1), "E2E_TRANSPORT_CAP")
    owners = COMMON | PHASE_OWNERS[phase]
    serving = "authority-reserve" in owners
    if serving:
        owners["authority-reserve"] = reserve_cap
    writer_exists = phase is not TransportPhase.POSTGRES_BOOTSTRAP
    require(_valid_identity(expected_identity, serving, writer_exists)
            and _valid_identity(observed_identity, serving, writer_exists)
            and expected_identity == observed_identity, "E2E_TRANSPORT_IDENTITY")
    for evidence in (declared, effective):
        require(isinstance(evidence, Mapping) and evidence.keys() == owners.keys(), "E2E_TRANSPORT_OWNERS")
        require(all(_count(value, minimum=1) for value in evidence.values()), "E2E_TRANSPORT_CAP")
    require(declared == effective, "E2E_TRANSPORT_CAP_MISMATCH")
    require(all(cap is None or declared[owner] == cap for owner, cap in owners.items()), "E2E_TRANSPORT_CAP")

    if phase is TransportPhase.OPENFGA_MIGRATION:
        for receipt in (expected_openfga, observed_openfga):
            require(isinstance(openfga, OpenFgaBacking) and isinstance(receipt, OpenFgaRoleEvidence)
                    and receipt.postgres_pod == observed_identity.postgres_pod
                    and receipt.role == openfga.role == f"k6_fga_{openfga.run_id}"
                    and receipt.database == OPENFGA_DATABASE
                    and all(type(oid) is int and 0 < oid < 2**32 for oid in (receipt.role_oid, receipt.database_oid))
                    and _count(receipt.connection_limit, minimum=1)
                    and receipt.connection_limit == openfga.connection_limit == effective["openfga-migration"]
                    and type(receipt.attributes) is frozenset and receipt.attributes == {"LOGIN"}
                    and receipt.memberships == (), "E2E_TRANSPORT_OPENFGA_ROLE")
        require(expected_openfga == observed_openfga, "E2E_TRANSPORT_OPENFGA_ROLE")
    else:
        require(openfga is None and expected_openfga is None and observed_openfga is None,
                "E2E_TRANSPORT_OPENFGA_ROLE")

    require(isinstance(limits, PostgresLimits) and limits.wal_level == "logical"
            and all(_count(value) for name, value in vars(limits).items() if name != "wal_level")
            and limits.max_connections > limits.superuser_reserved_connections, "E2E_TRANSPORT_SETTINGS")
    require(isinstance(margin, ReplicationMargin)
            and _count(margin.other_background_workers)
            and all(_count(value, minimum=1) for name, value in vars(margin).items()
                    if name != "other_background_workers"), "E2E_TRANSPORT_MARGIN")

    # Two published tables can sync concurrently. Steady-state phases
    # require prior proof that initial sync and its transient slots drained.
    sync_workers = 2 if phase is TransportPhase.REPLICA_COPY else 0
    logical_workers = int(serving) + sync_workers
    senders = logical_workers + margin.sender_reconnect if serving else 0
    normal = limits.max_connections - limits.superuser_reserved_connections
    # Conservatively charge sender pressure to the regular envelope as well.
    require(sum(declared.values()) + senders <= normal, "E2E_TRANSPORT_CONNECTIONS")
    if serving:
        require(senders <= limits.max_wal_senders, "E2E_TRANSPORT_SENDERS")
        require(logical_workers + margin.spare_slots <= limits.max_replication_slots, "E2E_TRANSPORT_SLOTS")
        require(logical_workers + margin.spare_logical_workers <= limits.max_logical_replication_workers,
                "E2E_TRANSPORT_LOGICAL_WORKERS")
        require(sync_workers <= limits.max_sync_workers_per_subscription, "E2E_TRANSPORT_SYNC_WORKERS")

    # The logical replication launcher also occupies a shared worker slot.
    worker_processes = logical_workers + 1 + margin.other_background_workers + margin.spare_worker_processes
    require(worker_processes <= limits.max_worker_processes, "E2E_TRANSPORT_WORKER_PROCESSES")
