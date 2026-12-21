"""Run-owned Samba and HTTP Negotiate peer infrastructure for the AD shard."""
from pathlib import Path
import re
import uuid

from binaries import require, strict_json
from recovery_mesh import container, secret_volume
from runtime import hosted

HERE = Path(__file__).parent
KDC_FORWARD = 18452
DEX_BACKEND = "127.0.0.1:18454"


def build(campaign):
    """Package external peers only, from the pinned Ubuntu runtime and an empty context."""
    hosted()
    runtime = campaign.r
    state = campaign.state
    require(state.get("shard") == "enterprise-ad" and re.fullmatch(r"[a-f0-9]{32}", state["run_id"])
            and "samba_image" not in state, "E2E_SAMBA_SHARD")
    tag = "oodhive-k6-samba:" + state["run_id"]
    base = strict_json((HERE / "images.lock.json").read_bytes())["runtime"]
    require(re.fullmatch(r"ubuntu:24\.04@sha256:[a-f0-9]{64}", base), "E2E_SAMBA_BASE")
    iid = campaign.root / "private/samba.iid"
    require(not iid.exists() and not iid.is_symlink(), "E2E_SAMBA_IMAGE_REPLAY")
    try:
        runtime.docker(["build", "--platform", "linux/amd64", "--iidfile", str(iid), "--build-arg",
                        "RUNTIME_IMAGE=" + base, "--tag", tag, "-"],
                       stdin=(HERE / "Dockerfile.samba").read_bytes(), timeout=480)
    finally:
        runtime.observe_images()
    identity = iid.read_text(encoding="ascii").strip()
    require(re.fullmatch(r"sha256:[a-f0-9]{64}", identity)
            and runtime.docker(["image", "inspect", "--format", "{{.Id}}", tag]).decode().strip() == identity,
            "E2E_SAMBA_IMAGE")
    runtime.cli("kind", ["load", "docker-image", "--name", state["cluster"], tag], timeout=150)
    state["samba_image"] = dict(id=identity, tag=tag)
    runtime.save()


def image(state):
    record = state["samba_image"]
    require(state.get("shard") == "enterprise-ad" and re.fullmatch(r"sha256:[a-f0-9]{64}", record["id"])
            and record["tag"] == "oodhive-k6-samba:" + state["run_id"], "E2E_SAMBA_IMAGE")
    return record["tag"]


def configure_dc(pod):
    # This safe Kubernetes setting is local to the isolated Pod network namespace.
    # Only loopback serves port 88 and 636. No host capabilities or host networking.
    pod["securityContext"]["sysctls"] = [{"name": "net.ipv4.ip_unprivileged_port_start", "value": "88"}]
    for volume in pod["volumes"]:
        if "emptyDir" in volume:
            volume["emptyDir"]["medium"] = "Memory"
    dc, = pod["containers"]
    dc["imagePullPolicy"] = "Never"
    dc["command"] = ["python3", "-B", "/fixture/samba_dc.py", "serve"]
    dc["resources"]["limits"]["memory"] = "768Mi"


def add_negotiate(campaign, pod, name, files):
    """Dex listens on Pod loopback. Only this front end gets the HTTP service key."""
    secret = name + "-kerberos"
    campaign.secret(secret, files)
    pod["volumes"].extend([secret_volume("kerberos", secret, sorted(files)),
                           {"name": "httpd", "emptyDir": {"medium": "Memory", "sizeLimit": "32Mi"}}])
    front = container("negotiate", image(campaign.state),
                      ["apache2", "-f", "/fixture/httpd.conf", "-DFOREGROUND"],
                      [{"name": "KRB5_CONFIG", "value": "/fixture/krb5.conf"},
                       # MIT Kerberos defaults to /var/tmp on Ubuntu. Keep replay
                       # protection active on the front end's private memory volume.
                       {"name": "KRB5RCACHEDIR", "value": "/tmp"},
                       {"name": "K6_PROVIDER_UID", "valueFrom": {"fieldRef": {"fieldPath": "metadata.uid"}}}],
                      [{"name": "kerberos", "mountPath": "/fixture", "readOnly": True},
                       {"name": "httpd", "mountPath": "/tmp"}])
    front["securityContext"]["readOnlyRootFilesystem"] = True
    dex, = pod["containers"]
    front["ports"] = dex.pop("ports")
    pod["containers"].append(front)


def integrated_provider(config, credential, person, crt, key):
    """Bind the one authenticated test principal to its operator-issued immutable ID."""
    require(type(credential) is bytes and 0 < len(credential) <= 65536
            and str(uuid.UUID(person)) == person and uuid.UUID(person).int != 0, "E2E_SAMBA_HTTP_MATERIAL")
    config["web"] = {"http": DEX_BACKEND}
    config["connectors"] = [{"type": "authproxy", "id": "kerberos", "name": "Work session",
                             "config": {"userIDHeader": "X-Remote-User-Id"}}]
    config["oauth2"]["skipApprovalScreen"] = True
    template = (HERE / "config/samba-httpd.conf.in").read_text(encoding="ascii")
    return {"tls.crt": crt, "tls.key": key, "http.keytab": credential, "ready.txt": "ready",
            "krb5.conf": (HERE / "config/samba-krb5.conf").read_bytes(),
            "httpd.conf": template.replace("__AD_PERSON__", person)}


def _provider_log(campaign, uid, path):
    pod = campaign.pod("dex")
    require(pod["metadata"]["uid"] == uid, "E2E_SAMBA_PROVIDER_ID")
    require(path in ("/tmp/kerberos-status", "/tmp/kerberos-ready-status"), "E2E_SAMBA_LOG")
    # Require a non-empty replay cache when accepting real provider callbacks.
    # Readiness diagnostics must also work if the cache could not be created.
    read_status = """test "$K6_PROVIDER_UID" = "$1"
if [ "$2" = /tmp/kerberos-status ]; then
    test "$KRB5RCACHEDIR" = /tmp
    test -s "/tmp/krb5_$(id -u).rcache2"
fi
head -c 513 "$2" """
    return campaign.r.k(["exec", pod["metadata"]["name"], "-c", "negotiate", "--",
                         "/bin/sh", "-ec", read_status,
                         "status", uid, path], timeout=8)


def readiness_status(campaign, uid):
    """Only HTTP statuses and presence of Negotiate; never read credentials or request URLs."""
    raw = _provider_log(campaign, uid, "/tmp/kerberos-ready-status")
    require(len(raw) <= 512 and re.fullmatch(rb"(?:[1-5][0-9]{2} [-1]\n){0,16}", raw),
            "E2E_SAMBA_READINESS_STATUS")
    return [{"status": int(line[:3]), "negotiate": line[4:] == b"1"} for line in raw.splitlines()]


def callback_status(campaign, uid):
    raw = _provider_log(campaign, uid, "/tmp/kerberos-status")
    require(0 < len(raw) <= 512 and re.fullmatch(rb"(?:(?:401|30[237])\n)+", raw), "E2E_SAMBA_HTTP_STATUS")
    return [int(line) for line in raw.splitlines()]
