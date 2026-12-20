"""Short-lived private credentials. Only the exact receiver gets each credential or pin."""
from base64 import urlsafe_b64encode
from hashlib import sha256
import secrets
import ssl

from pki import identities, mesh_hostname
from runtime import NS


class DirectoryMaterial:
    def __init__(self, root, run):
        names = identities(run, companion_mesh=True)
        self.root = root
        self.run = run
        self.fence_san = names["hive-fence"][0].removeprefix("DNS:")
        self.directory = names["directory"][0].removeprefix("DNS:")
        self.close = secrets.token_urlsafe(32)
        self.link = secrets.token_urlsafe(32)
        self.control = secrets.token_urlsafe(32)
        self.access = secrets.token_urlsafe(32)
        self.content = secrets.token_urlsafe(32)

    def pin(self, name):
        leaf = ssl.PEM_cert_to_DER_cert((self.root / (name + ".crt")).read_text(encoding="ascii"))
        return sha256(leaf).digest()

    def identity(self, name):
        return (self.root / (name + ".crt")).read_bytes() + (self.root / (name + ".key")).read_bytes()

    def iam(self, files):
        fingerprint = urlsafe_b64encode(self.pin("hive-fence")).decode("ascii").rstrip("=")
        config = f"""
[directory_enrollment]
enabled = true
[directory_enrollment.http]
hive_client_san = "{self.fence_san}"
hive_client_leaf_sha256 = "{fingerprint}"
token_file = "/app/config/close-token"
link_token_file = "/app/config/link-token"
"""
        for name in ("k6.toml", "development.toml"):
            files[name] += config
        files.update({"close-token": self.close, "link-token": self.link})

    def hive(self, base):
        config = f"""
[directory_enrollment]
enabled = true
provisioning = true
[directory_enrollment.http]
origin = "https://iam.{NS}.svc.cluster.local:8443"
iam_ca_file = "/app/certs/ca.crt"
identity_file = "/app/config/fence.pem"
token_file = "/app/config/close-token"
link_token_file = "/app/config/link-token"
timeout_seconds = 6
[directory_enrollment.work_connect]
origin = "https://{self.directory}:8443"
identity_file = "/app/config/control.pem"
ca_file = "/app/certs/ca.crt"
token_file = "/app/config/control-token"
[directory_enrollment.project_peer]
client_leaf_sha256 = {list(self.pin("manifesto-access"))}
token_sha256 = {list(sha256(self.access.encode("ascii")).digest())}
custody_token_sha256 = {list(sha256(self.content.encode("ascii")).digest())}
"""
        return {"k6.toml": base + config, "close-token": self.close, "link-token": self.link,
                "control-token": self.control, "fence.pem": self.identity("hive-fence"),
                "control.pem": self.identity("hive-provisioning")}

    def manifesto(self, base):
        config = f"""
[directory_access]
origin = "https://{mesh_hostname(self.run, "hive")}:8443"
identity_file = "/app/config/decision.pem"
ca_file = "/app/certs/ca.crt"
token_file = "/app/config/decision-token"
custody_token_file = "/app/config/content-token"
"""
        return {"k6.toml": base + config, "decision-token": self.access, "content-token": self.content,
                "decision.pem": self.identity("manifesto-access")}
