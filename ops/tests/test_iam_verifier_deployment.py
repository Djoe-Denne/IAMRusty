"""Offline contract for IAM's operator-owned verifier profile. No credential reads."""
from pathlib import Path
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[2]
MESH = ROOT / "ops/deploy/apps/overlays/kind-mesh"
PREFIX = "IAM_PASSWORD_VERIFIER__"
MOUNT = "/run/iam-verifier"
POLICY = {
    "PROFILE": "standard",
    "TLS_GROUP": "X25519MLKEM768",
    "WORKERS": "2",
    "CA_FILE": MOUNT + "/ca.crt",
    "TOKEN_FILE": MOUNT + "/token",
}


class VerifierDeploymentTests(unittest.TestCase):
    def test_compose_uses_the_private_iam_directory_on_both_entry_points(self):
        for location in ("docker-compose.yml", "services/IAMRusty/docker-compose.yml"):
            with self.subTest(location=location):
                services = yaml.safe_load((ROOT / location).read_text(encoding="utf-8"))["services"]
                app = services["iam-service"]
                self.assertEqual(app.get("mem_limit"), "1536m")
                settings = dict(item.split("=", 1) for item in app["environment"] if item.startswith(PREFIX))
                self.assertEqual(settings, {PREFIX + key: value for key, value in POLICY.items()})
                inputs = [item["path"] for item in app["env_file"] if isinstance(item, dict)]
                profile, = [name for name in inputs if "OODHIVE_IAM_VERIFIER_DIR" in name]
                self.assertTrue(profile.endswith("/profile.env"))
                mounts = [(name, item) for name, service in services.items()
                          for item in service.get("volumes", []) if isinstance(item, dict)
                          and "OODHIVE_IAM_VERIFIER_DIR" in item.get("source", "")]
                self.assertEqual(mounts, [("iam-service", {
                    "type": "bind", "source": profile.removesuffix("/profile.env") + "/runtime",
                    "target": MOUNT, "read_only": True, "bind": {"create_host_path": False},
                })])

    def test_kind_mesh_uses_explicit_settings_and_refreshable_role_files(self):
        resources = yaml.safe_load_all((MESH / "platform-services.yaml").read_text(encoding="utf-8"))
        deployments = {d["metadata"]["name"]: d["spec"]["template"]["spec"]
                       for d in resources if d and d["kind"] == "Deployment"}
        spec = deployments["iam"]
        app, = [item for item in spec["containers"] if item["name"] == "iam"]
        self.assertEqual(app["resources"]["limits"]["memory"], "1536Mi")
        self.assertEqual(spec["securityContext"]["fsGroup"], app["securityContext"]["runAsGroup"])
        settings = {item["name"].removeprefix(PREFIX): item for item in app["env"]
                    if item["name"].startswith(PREFIX)}
        for key, value in POLICY.items():
            self.assertEqual(settings[key].get("value"), value)
        for key in ("ORIGIN", "KEY_ID", "VERSION", "PREVIOUS_UNTIL"):
            ref = settings[key]["valueFrom"]["secretKeyRef"]
            self.assertEqual(ref["name"], "iam-password-verifier")
            self.assertEqual(ref["key"], key.lower().replace("_", "-"))
            self.assertIs(ref.get("optional", False), key == "PREVIOUS_UNTIL")
        bindings = [(name, vol) for name, pod in deployments.items() for vol in pod.get("volumes", [])
                    if vol.get("secret", {}).get("secretName") == "iam-password-verifier"]
        (name, volume), = bindings
        self.assertEqual(name, "iam")
        self.assertEqual(volume["secret"]["defaultMode"], 0o440)
        self.assertEqual({i["key"]: i["path"] for i in volume["secret"]["items"]},
                         {"token": "token", "ca.crt": "ca.crt"})
        mount, = [m for m in app["volumeMounts"] if m["name"] == volume["name"]]
        self.assertEqual(mount, {"name": volume["name"], "mountPath": MOUNT, "readOnly": True})

    def test_mesh_verifier_egress_is_scoped_to_iam_and_the_provider(self):
        policies = yaml.safe_load_all((MESH / "networkpolicy.yaml").read_text(encoding="utf-8"))
        routes = [(p["spec"]["podSelector"], rule) for p in policies if p
                  for rule in p["spec"].get("egress", [])
                  if any(port["port"] == 8200 for port in rule.get("ports", []))]
        self.assertEqual(routes, [({"matchLabels": {"app.kubernetes.io/name": "iam"}}, {
            "to": [{
                "namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "aiforall-verifier"}},
                "podSelector": {"matchLabels": {"app.kubernetes.io/name": "iam-password-verifier"}},
            }],
            "ports": [{"port": 8200, "protocol": "TCP"}],
        })])
