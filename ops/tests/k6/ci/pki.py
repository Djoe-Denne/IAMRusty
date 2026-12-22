"""Run-owned ephemeral TLS material for the closed CI fixture names.

The caller owns the private output directory and pinned OpenSSL executor.
No operator PKI, trust-store mutation, network access or Kubernetes deployment.
"""
from datetime import datetime, timedelta, timezone
from pathlib import Path
import re
from tempfile import TemporaryDirectory

COMPANIONS = ("hive", "manifesto", "telegraph")
CLIENT_ONLY = (
    "hive-fence",
    "hive-provisioning",
    "hive-address",
    "manifesto-access",
    "sentinel-projection",
    "manifesto-authz",
)
ORGANIZATION_SLUG = "k6-scope"


def mesh_hostname(run_id, service):
    return f"k6-{run_id}-mesh-{service}.aiforall-local-full.svc.cluster.local"


def identities(run_id, *, companion_mesh=False):
    if not isinstance(run_id, str) or not re.fullmatch(r"[a-f0-9]{32}", run_id):
        raise ValueError("PKI_RUN_ID")
    suffix = ".aiforall-local-full.svc.cluster.local"
    name = "k6-" + run_id
    names = {
        "iam-service": ["DNS:iam" + suffix, "DNS:" + name + "-iam" + suffix],
        # Same CA, deliberately no IAM SAN, for the causal negative phase.
        "hive-service": ["DNS:hive-service"],
        "envoy-mesh": ["DNS:localhost", "IP:127.0.0.1", "DNS:envoy-mesh",
                       "DNS:" + name + "-envoy" + suffix],
        "oauth": ["DNS:" + name + "-oauth" + suffix],
        "idp": ["DNS:" + name + "-idp" + suffix, "DNS:localhost", "IP:127.0.0.1"],
        "ext-authz": ["DNS:ext-authz", "DNS:ext-authz" + suffix],
        "browser-check": ["DNS:browser-check", "DNS:browser-check" + suffix],
        "late-check": ["DNS:late-check" + suffix],
        "postgres": ["DNS:postgres", "DNS:postgres" + suffix],
        # v1.8.5's HTTP gateway dials the configured loopback gRPC listener
        # with hostname verification, using the same server certificate.
        "openfga": ["DNS:openfga", "DNS:openfga" + suffix, "IP:127.0.0.1"],
        "localstack": ["DNS:localstack", "DNS:localstack" + suffix, "DNS:localhost", "IP:127.0.0.1"],
        "redis": ["DNS:redis", "DNS:redis" + suffix],
    }
    if companion_mesh:
        names.update({f"mesh-{service}": ["DNS:" + mesh_hostname(run_id, service)] for service in COMPANIONS})
        for role in CLIENT_ONLY:
            names[role] = ["DNS:" + name + "-" + role + suffix]
        names["directory"] = ["DNS:" + name + "-directory" + suffix]
        names["scim"] = ["IP:127.0.0.1"]
        names["transit"] = ["DNS:" + name + "-transit" + suffix, "IP:127.0.0.1"]
        names["verifier"] = ["DNS:" + name + "-verifier" + suffix, "IP:127.0.0.1"]
    return names


def _issue_leaves(root, names, execute):
    # OpenSSL 3.0's x509 -days has whole-day precision. The ca command
    # accepts explicit UTC boundaries and writes its own index and copies.
    # Keep these in a fresh private directory, including on failed issuance.
    with TemporaryDirectory(dir=root, prefix=".issuer-") as directory:
        issuer = Path(directory)
        config = issuer / "ca.cnf"
        (issuer / "index").touch(mode=0o600, exist_ok=False)
        config.write_text(
            "[ca]\ndefault_ca = issuer\n[issuer]\n"
            f'database = "{issuer.as_posix()}/index"\nnew_certs_dir = "{issuer.as_posix()}"\n'
            "rand_serial = yes\ndefault_md = sha256\npolicy = subject\n"
            "[subject]\ncommonName = supplied\n", encoding="utf-8")
        start = datetime.now(timezone.utc)
        end = start + timedelta(hours=1)
        for name, sans in names.items():
            extension = root / (name + ".ext")
            usage = "clientAuth" if name in CLIENT_ONLY else "serverAuth,clientAuth"
            with extension.open("x", encoding="ascii") as output:
                output.write("basicConstraints=critical,CA:FALSE\n"
                             "keyUsage=critical,digitalSignature,keyEncipherment\n"
                             f"extendedKeyUsage={usage}\n"
                             "subjectAltName=" + ",".join(sans) + "\n")
            extension.chmod(0o600)
            execute(["req", "-new", "-newkey", "rsa:2048", "-noenc", "-sha256", "-subj", "/CN=" + name,
                     "-keyout", str(root / (name + ".key")), "-out", str(root / (name + ".csr"))])
            execute(["ca", "-batch", "-notext", "-rand_serial", "-config", str(config),
                     "-cert", str(root / "ca.crt"), "-keyfile", str(root / "ca.key"),
                     "-startdate", start.strftime("%Y%m%d%H%M%SZ"), "-enddate", end.strftime("%Y%m%d%H%M%SZ"),
                     "-in", str(root / (name + ".csr")), "-extfile", str(extension),
                     "-out", str(root / (name + ".crt"))])


def generate(directory, run_id, execute, *, companion_mesh=False):
    """Create fresh material only; execute accepts an OpenSSL argument list.

    Refuse existing paths rather than overwrite a key. All private files are
    covered by the caller's umask/private root; permission errors stay fatal.
    """
    names = identities(run_id, companion_mesh=companion_mesh)
    root = Path(directory)
    # These paths are also quoted in the private OpenSSL configuration.
    if (not root.is_absolute() or root.is_symlink() or not root.is_dir()
            or any(ch in root.as_posix() for ch in '\r\n"\\$')):
        raise ValueError("PKI_PRIVATE_DIRECTORY")
    signers = ["platform"]
    if companion_mesh:
        signers.append("organization")
    paths = [root / name for name in ("ca.key", "ca.crt")]
    paths += [root / f"{signer}-signing.{extension}" for signer in signers for extension in ("pem", "pub")]
    paths += [root / (name + extension) for name in names for extension in (".key", ".csr", ".crt", ".ext")]
    if any(path.exists() or path.is_symlink() for path in paths):
        raise ValueError("PKI_OUTPUT_COLLISION")
    # The canonical path check also rejects symlinked parents.
    if root != root.resolve():
        raise ValueError("PKI_PRIVATE_DIRECTORY")
    execute(["req", "-x509", "-newkey", "rsa:3072", "-noenc", "-sha256", "-days", "1",
             "-subj", "/CN=k6-ci-" + run_id, "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
             "-addext", "keyUsage=critical,keyCertSign,cRLSign",
             "-keyout", str(root / "ca.key"), "-out", str(root / "ca.crt")])
    _issue_leaves(root, names, execute)
    for signer in signers:
        private, public = root / f"{signer}-signing.pem", root / f"{signer}-signing.pub"
        execute(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:3072", "-out", str(private)])
        execute(["pkey", "-in", str(private), "-pubout", "-out", str(public)])
    for path in paths:
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError("PKI_OUTPUT_MISSING")
        path.chmod(0o600)
