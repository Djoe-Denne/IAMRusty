"""Offline contracts for run-owned Redis 7.2.7 TLS + per-service admission ACLs."""
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock

CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(CI))
import admission_redis as ar
from binaries import Refused
import campaign as c

RUN = "a" * 32
OWNER = "00000000-0000-4000-8000-000000000001"
OTHER = "00000000-0000-4000-8000-000000000002"


class AdmissionRedisTests(unittest.TestCase):
    def test_acls_disable_default_and_isolate_each_service_keyspace(self):
        fixture = ar.AdmissionRedis(RUN)
        lines = fixture.acl_text().splitlines()
        self.assertEqual(lines[0], "user default off")
        self.assertIn("user probe on >" + fixture.probe_password, lines[1])
        self.assertIn("resetkeys resetchannels -@all +hello +ping", lines[1])
        for service in ar.SERVICES:
            matching = [line for line in lines if line.startswith(f"user admission-{service} ")]
            self.assertEqual(len(matching), 1)
            rule = matching[0]
            self.assertIn(f"~admission:v1:{{{service}}}:*", rule)
            self.assertIn("-@all +hello +ping +eval +evalsha +get +pttl +set", rule)
            self.assertNotIn("flush", rule.lower())
        hive_authz, = [line for line in lines if line.startswith("user authz-hive ")]
        self.assertIn("&authz:v1:wake:hive -@all +hello +ping +publish +subscribe +unsubscribe", hive_authz)
        self.assertNotIn("authz:v1:wake:manifesto", hive_authz)
        manifesto_authz, = [line for line in lines if line.startswith("user authz-manifesto ")]
        self.assertIn(
            "&authz:v1:wake:hive &authz:v1:wake:manifesto -@all +hello +ping +publish +subscribe +unsubscribe",
            manifesto_authz,
        )
        self.assertEqual(
            len({fixture.probe_password, *fixture.passwords.values(), *fixture.authz_passwords.values()}),
            7,
        )

    def test_redis_options_harden_configmap_and_deployment_in_place(self):
        fixture = ar.AdmissionRedis(RUN)
        cm = {
            "kind": "ConfigMap",
            "metadata": {"name": "kind-local-redis-tls"},
            "data": {"redis.conf": "bind 0.0.0.0\nprotected-mode no\nport 0\ntls-port 6379\n"},
        }
        dep = {
            "kind": "Deployment",
            "metadata": {"name": "redis"},
            "spec": {"template": {"spec": {
                "containers": [{
                    "name": "redis",
                    "readinessProbe": {"exec": {"command": ["sh", "-ec", 'test "$(redis-cli --tls --raw PING)" = PONG']}},
                    "volumeMounts": [],
                }],
                "volumes": [],
            }}},
        }
        fixture.redis_options(cm)
        fixture.redis_options(dep)
        conf = cm["data"]["redis.conf"]
        self.assertIn("protected-mode yes", conf)
        self.assertNotIn("protected-mode no", conf)
        self.assertIn("maxmemory 128mb", conf)
        self.assertIn("maxmemory-policy noeviction", conf)
        self.assertIn("aclfile /etc/redis-acl/users.acl", conf)
        container = dep["spec"]["template"]["spec"]["containers"][0]
        self.assertIn("--user probe --raw PING", container["readinessProbe"]["exec"]["command"][-1])
        self.assertEqual(container["env"][0], {
            "name": "REDISCLI_AUTH",
            "valueFrom": {"secretKeyRef": {"name": f"k6-{RUN}-redis-acl", "key": "probe-password"}},
        })
        self.assertIn({"name": "acl", "mountPath": "/etc/redis-acl", "readOnly": True}, container["volumeMounts"])

    def test_provision_and_rotation_keep_disjoint_secrets_and_atomic_patch(self):
        fixture = ar.AdmissionRedis(RUN)
        parent = c.Campaign(Mock(directory=Path("unused"), state={"run_id": RUN, "name": f"k6-{RUN}"}))
        parent.secret = Mock()
        fixture.provision(parent)
        created = {call.args[0]: call.args[1] for call in parent.secret.call_args_list}
        self.assertEqual(set(created), {
            f"k6-{RUN}-redis-acl",
            *(f"k6-{RUN}-admission-{svc}" for svc in ar.SERVICES),
            *(f"k6-{RUN}-authz-{svc}" for svc in ar.AUTHZ_SERVICES),
        })
        for svc in ar.SERVICES:
            self.assertEqual(len(created[f"k6-{RUN}-admission-{svc}"]["key"]), 32)
        rotated = fixture.rotate_window_secret(parent, "iam", "nat")
        self.assertEqual(rotated, f"k6-{RUN}-admission-iam-nat")
        rot_data = parent.secret.call_args.args[1]
        self.assertEqual(rot_data["password"], fixture.passwords["iam"])
        self.assertNotEqual(rot_data["key"], fixture.keys["iam"])

    def test_run_shared_nat_admission_patches_both_deployments_and_runs_scenario(self):
        parent = c.Campaign(Mock(directory=Path("unused"), state={"run_id": RUN, "name": f"k6-{RUN}"}))
        parent.admission_redis = ar.AdmissionRedis(RUN)
        parent.secret = Mock()
        parent.receipt = Mock(side_effect=lambda kind, name: {"kind": kind, "name": name, "uid": "uid-" + name})
        parent.r.k.side_effect = [
            json.dumps([{"name": "tls"}, {"name": "admission", "secret": {"secretName": f"k6-{RUN}-admission-iam"}}]).encode(),
            b"deployment.apps/iam",
            json.dumps([{"name": "tls"}, {"name": "admission", "secret": {"secretName": f"k6-{RUN}-admission-ext-authz"}}]).encode(),
            b"deployment.apps/bc",
        ]
        parent.rollout = Mock()
        parent.wait_endpoint = Mock()
        parent.scenario = Mock()
        accounts = {
            "auth-browser-logout": {"id": OWNER, "email": f"{RUN}-auth-browser-logout@example.invalid", "password": "a"},
            "owner-attested": {"id": OTHER, "email": f"{RUN}-owner-attested@example.invalid", "password": "b"},
        }
        parent.run_shared_nat_admission(accounts)
        patch_calls = [call.args[0] for call in parent.r.k.call_args_list if call.args[0][0] == "patch"]
        self.assertEqual(len(patch_calls), 2)
        iam_ops = json.loads(patch_calls[0][patch_calls[0].index("-p") + 1])
        bc_ops = json.loads(patch_calls[1][patch_calls[1].index("-p") + 1])
        self.assertEqual(iam_ops[-1]["value"], {"name": "IAM_SECURITY__RATE_LIMIT__SOURCE_LIMIT", "value": "3"})
        self.assertEqual(bc_ops[-1]["value"], {"name": "EXT_AUTHZ_ADMISSION_READ_LIMIT", "value": "1"})
        parent.wait_endpoint.assert_called_once_with()
        parent.scenario.assert_called_once_with(
            c.SHARED_NAT_ADMISSION_CASE,
            browser_account={"run_id": RUN, "owner": accounts["auth-browser-logout"], "other": accounts["owner-attested"]},
        )
        with self.assertRaisesRegex(Refused, "E2E_SHARED_NAT_SCOPE"):
            parent.run_shared_nat_admission({**accounts, "owner-attested": accounts["auth-browser-logout"]})


if __name__ == "__main__":
    unittest.main()
