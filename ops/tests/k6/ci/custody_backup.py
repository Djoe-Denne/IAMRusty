"""Verify a physical copy of the disposable custody shard without restoring live state."""
from pathlib import Path
import re
import uuid

from binaries import require, strict_json


def configure(item):
    """Only invoked for the custody shard's rendered, not yet deployed PostgreSQL resources."""
    name = item["metadata"]["name"]
    if item["kind"] == "ConfigMap" and name == "kind-local-postgres-tls":
        # A physical copy uses a separate replication connection. No TCP grant,
        # password, new role or change to the application's database access.
        item["data"]["pg_hba.conf"] = "local replication postgres peer\n" + item["data"]["pg_hba.conf"]
    if item["kind"] == "Deployment" and name == "postgres":
        pod = item["spec"]["template"]["spec"]
        postgres, = [c for c in pod["containers"] if c["name"] == "postgres"]
        pod["volumes"].append({"name": "restore", "emptyDir": {"sizeLimit": "512Mi"}})
        postgres["volumeMounts"].append({"name": "restore", "mountPath": "/run/restore"})
        postgres["env"].append({"name": "K6_RESTORE_UID", "valueFrom": {"fieldRef": {"fieldPath": "metadata.uid"}}})


def verify(campaign, organization):
    """No connection parameters are taken from the browser. The clone has no network listener."""
    state = campaign.state
    run = state["run_id"]
    require(state.get("shard") == "enterprise-custody" and re.fullmatch(r"[a-f0-9]{32}", run)
            and state["name"] == "k6-" + run and state["values"]["database"] == "k6_" + run
            and str(uuid.UUID(organization)) == organization == campaign.work_tenants[2],
            "E2E_CUSTODY_BACKUP_SCOPE")
    pod = campaign.postgres_pod()
    meta = strict_json(campaign.r.k(["get", "pod", pod, "-o", "json"]))["metadata"]
    owner, = meta["ownerReferences"]
    require(owner["kind"] == "ReplicaSet" and not meta.get("deletionTimestamp"), "E2E_CUSTODY_BACKUP_POD")
    rs = strict_json(campaign.r.k(["get", "replicaset", owner["name"], "-o", "json"]))["metadata"]
    deployment, = rs["ownerReferences"]
    require(owner["uid"] == rs["uid"] and not rs.get("deletionTimestamp")
            and deployment["kind"] == "Deployment" and deployment["name"] == "postgres"
            and deployment["uid"] == campaign.receipt("Deployment", "postgres")["uid"],
            "E2E_CUSTODY_BACKUP_OWNER")
    script = Path(__file__).with_name("custody_backup.sh").read_bytes()
    result = campaign.r.k(["exec", "-i", pod, "-c", "postgres", "--", "/bin/sh", "-eu", "-s", "--",
                           meta["uid"], "k6_" + run + "_hive", organization], stdin=script, timeout=100)
    require(result == b"verified-ciphertext-restore\n", "E2E_CUSTODY_PHYSICAL_RESTORE")
    return 1
