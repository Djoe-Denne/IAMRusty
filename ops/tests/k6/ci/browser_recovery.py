"""Observations used by hosted browser signup and password recovery."""

import re
import time

from binaries import Refused, require

IAM_DOWNSTREAM_COUNTER = "cluster.iam.upstream_rq_total"
SUBSCRIBER_EPOCHS = "iam_session_liveness_epochs"


def wait_for(condition, error, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = condition()
        if value:
            return value
        time.sleep(0.2)
    raise Refused(error)


def fixture_event_token(sql, database, subject, event, field):
    # Event/field names are constants and the account ID is validated before use.
    # SQL stdout remains private.
    token = sql(
        f"SELECT payload_json->'data'->>'{field}' FROM public.rustycog_outbox_events "
        f"WHERE aggregate_id = '{subject}' AND event_type = '{event}' "
        "ORDER BY created_at DESC LIMIT 1;", database)
    require(re.fullmatch(r"[a-zA-Z0-9_-]{16,100}", token), "E2E_RESET_FIXTURE_EVENT")
    return token


def epoch_apply_paused(sql, database):
    return (sql(
        "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_locks "
        f"WHERE relation = 'public.{SUBSCRIBER_EPOCHS}'::regclass "
        "AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) "
        "AND mode = 'ShareLock' AND granted);", database) == "t"
        and sql("SELECT EXISTS (SELECT 1 FROM public.iam_session_liveness_ready);", database) == "t")


def apply_waits_for_epoch_write(sql, database):
    return sql(
        "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_locks l JOIN pg_catalog.pg_stat_subscription s USING (pid) "
        f"WHERE s.subname = 'iam_projection' AND l.relation = 'public.{SUBSCRIBER_EPOCHS}'::regclass "
        "AND l.database = (SELECT oid FROM pg_database WHERE datname = current_database()) "
        "AND l.mode = 'RowExclusiveLock' AND NOT l.granted);", database) == "t"
