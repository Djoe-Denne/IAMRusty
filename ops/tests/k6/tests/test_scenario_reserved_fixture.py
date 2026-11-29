"""Synthetic inputs to the real hosted workload projection, without a cluster."""
from dataclasses import replace
import json
from pathlib import Path
import sys
import tomllib
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
from binaries import RECOVERY_ROLE, Refused
import campaign
import recovery_mesh
from session_replica import SessionReplica


RUN = "a" * 32
NAME = "k6-" + RUN
TOKEN = "e" * 64


def projection_inputs():
    with patch("session_replica.secrets.token_hex", side_effect=["1" * 64, "2" * 64, "3" * 64, "4" * 64]):
        replica = SessionReplica(RUN, "k6_" + RUN)
    images = {role: f"fixture/{role}:test" for role in ("iam", "oauth", "envoy", "idp", "ext-authz", RECOVERY_ROLE)}
    baseline = 'internal_service_token = "' + replica.liveness_token + '"\n'
    return replica, images, {"k6.toml": baseline, "development.toml": baseline}


def settings():
    return campaign.ReserveLimits(max_connections=2, concurrency=1, spacing_ms=25,
                                  response_ms=480, response_margin_ms=80, checkout_ms=60,
                                  statement_ms=120, cleanup_ms=100)


class ReservedFixtureTests(unittest.TestCase):
    def test_unwired_campaign_refuses_reserve_before_host_checks(self):
        for requested in ("true", "TRUE"):
            with self.subTest(requested=requested), patch.dict(
                campaign.os.environ, {"K6_RESERVED_SESSION_FALLBACK": requested}
            ), patch.object(campaign, "hosted", side_effect=AssertionError("host checks reached")) as hosted:
                with self.assertRaisesRegex(Refused, "E2E_RESERVED_FIXTURE_NOT_ENABLED"):
                    campaign.prepare(None, None, None, None)
                hosted.assert_not_called()

    def test_limits_require_exact_integer_types_and_iam_bounds(self):
        limits = settings()
        for change in (
            {"max_connections": True}, {"max_connections": 2**32}, {"max_connections": 0},
            {"concurrency": 3}, {"concurrency": 0}, {"spacing_ms": 2**64}, {"spacing_ms": 0},
            {"response_ms": "480"}, {"response_ms": 600}, {"response_ms": 360},
            {"response_margin_ms": 0}, {"checkout_ms": 0}, {"statement_ms": -1}, {"cleanup_ms": 0},
        ):
            with self.subTest(change=change), self.assertRaisesRegex(Refused, "E2E_RESERVED_FIXTURE_LIMITS"):
                replace(limits, **change)

    def test_real_bootstrap_projection_selects_all_three_or_none(self):
        replica, images, iam = projection_inputs()
        baseline, legacy = campaign.fixture_projection(RUN, images, iam, replica, b"fixture-pem")
        values, secrets = campaign.fixture_projection(
            RUN, images, iam, replica, b"fixture-pem", reserve=settings(), reserve_token=TOKEN)
        self.assertNotIn("reservedFallback", baseline)
        self.assertEqual(set(legacy), {"iam-config", "replica-env"})
        self.assertEqual(legacy["replica-env"], replica.gateway_secret(b"fixture-pem"))
        self.assertIs(values["reservedFallback"], True)
        self.assertNotIn(TOKEN, json.dumps(values))
        self.assertEqual(secrets["iam-config"], iam)
        self.assertEqual(tomllib.loads(secrets["iam-reserved-config"]["k6.toml"])["session_fallback"],
                         vars(settings()) | {"token_env": "K6_IAM_RESERVED_FALLBACK_TOKEN"})
        self.assertEqual(secrets["session-fallback"], {"token": TOKEN})
        self.assertEqual([name for name, keys in secrets.items() if TOKEN in keys.values()], ["session-fallback"])
        worker = secrets["replica-env"]
        self.assertFalse(any("LIVENESS" in key for key in worker))
        self.assertNotIn(replica.liveness_token, worker.values())
        self.assertEqual(worker["workload.pem"], b"fixture-pem")
        self.assertEqual(worker["EXT_AUTHZ_CHECKPOINT_TOKEN"], legacy["replica-env"]["EXT_AUTHZ_CHECKPOINT_TOKEN"])
        self.assertEqual(worker["EXT_AUTHZ_REPLICA_GENERATION"], replica.generation)
        envoy = json.loads(values["envoySource"])
        route, deny = recovery_mesh.routes(envoy, "ci_session_authority")
        self.assertEqual(worker["EXT_AUTHZ_RESERVED_FALLBACK_URL"], replica.authority_url + "/fallback")
        self.assertTrue(worker["EXT_AUTHZ_RESERVED_FALLBACK_URL"].endswith(route["match"]["path"]))
        self.assertEqual(route["match"]["path"], "/iam/internal/auth/session-liveness/fallback")
        self.assertEqual(deny["direct_response"], {"status": 404})
        self.assertEqual(recovery_mesh.routes(envoy, "ci_browser"),
                         recovery_mesh.routes(json.loads(baseline["envoySource"]), "ci_browser"))

    def test_projection_refuses_inconsistent_mode_and_reused_capability(self):
        replica, images, iam = projection_inputs()
        for bundle, limits, token in (
            (images, None, TOKEN), (images, settings(), None),
            (images, settings(), replica.liveness_token), (images, settings(), replica.checkpoint_token),
            ({role: image for role, image in images.items() if role != RECOVERY_ROLE}, settings(), TOKEN),
            ({role: image for role, image in images.items() if role != "ext-authz"}, settings(), TOKEN),
        ):
            with self.subTest(has_limits=limits is not None), self.assertRaisesRegex(Refused, "E2E_RESERVED_FIXTURE"):
                campaign.fixture_projection(RUN, bundle, iam, replica, b"fixture-pem",
                                            reserve=limits, reserve_token=token)
