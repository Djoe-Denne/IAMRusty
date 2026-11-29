"""Offline route and render checks for the hosted Envoy fixture (no Helm or Envoy)."""

from copy import deepcopy
from pathlib import Path
import sys
import unittest

import yaml


CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(CI))
import late_check
import recovery_mesh

ENVOY_SOURCE = CI / "config" / "envoy.yaml"
LEGACY_PATH = "/iam/internal/auth/session-liveness"
RESERVED_PATH = LEGACY_PATH + "/fallback"
RESERVED_HEADER = "x-iam-session-fallback-token"
EXT_AUTHZ = "envoy.filters.http.ext_authz"
PRIVATE = "ci_session_authority"
RUN_ID = "a" * 32


def listener(config, name):
    match, = [item for item in config["static_resources"]["listeners"] if item["name"] == name]
    return match


def private_chain(config):
    chain, = listener(config, PRIVATE)["filter_chains"]
    return chain


class ReservedBoundaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        config = yaml.safe_load(ENVOY_SOURCE.read_text(encoding="utf-8"))
        cls.listeners = config["static_resources"]["listeners"]

    def virtual_host(self, listener_name):
        listener, = [entry for entry in self.listeners if entry["name"] == listener_name]
        chain, = listener["filter_chains"]
        manager, = [
            entry["typed_config"]
            for entry in chain["filters"]
            if entry["name"] == "envoy.filters.network.http_connection_manager"
        ]
        virtual_host, = manager["route_config"]["virtual_hosts"]
        return virtual_host

    def routes(self, listener_name):
        return self.virtual_host(listener_name)["routes"]

    def test_reserved_header_is_removed_only_on_the_public_virtual_host(self):
        public_host = self.virtual_host("ci_browser")
        private_host = self.virtual_host("ci_session_authority")
        self.assertIn(RESERVED_HEADER, public_host["request_headers_to_remove"])
        self.assertNotIn(RESERVED_HEADER, private_host.get("request_headers_to_remove", []))

    def test_public_ordinary_iam_prefix_keeps_its_protected_upstream(self):
        route, = [
            route
            for route in self.routes("ci_browser")
            if route["match"] == {"prefix": "/iam/"}
        ]
        self.assertEqual(route["route"]["cluster"], "iam")
        self.assertNotIn("typed_per_filter_config", route)

    def test_private_listener_keeps_legacy_post_and_default_rejection(self):
        routes = self.routes("ci_session_authority")
        legacy, fallback = routes
        self.assertEqual(
            legacy["match"],
            {
                "path": LEGACY_PATH,
                "headers": [{"name": ":method", "string_match": {"exact": "POST"}}],
            },
        )
        self.assertEqual(legacy["route"]["cluster"], "session_authority")
        self.assertEqual(fallback["match"], {"prefix": "/"})
        self.assertEqual(fallback["direct_response"]["status"], 404)
        self.assertNotIn("route", fallback)

    def test_public_reserved_path_has_unconditional_rejection_before_iam_prefix(self):
        routes = self.routes("ci_browser")
        iam_index, = [
            index for index, route in enumerate(routes) if route["match"] == {"prefix": "/iam/"}
        ]
        reserved_indices = [
            index for index, route in enumerate(routes) if route["match"].get("path") == RESERVED_PATH
        ]
        self.assertEqual(
            len(reserved_indices),
            1,
            "ci_browser needs one explicit reserved-path rejection before the /iam/ upstream",
        )
        reject_index, = reserved_indices
        self.assertLess(reject_index, iam_index)
        reject = routes[reject_index]
        # An exact path with no method, header, or query predicates applies
        # even when a request carries a valid user bearer.
        self.assertEqual(reject["match"], {"path": RESERVED_PATH})
        self.assertIn("direct_response", reject)
        self.assertIn(reject["direct_response"]["status"], range(400, 500))
        self.assertNotIn("route", reject)
        self.assertNotIn("redirect", reject)
        self.assertIs(reject["typed_per_filter_config"][EXT_AUTHZ]["disabled"], True)

    def recovery_source(self):
        config = yaml.safe_load(ENVOY_SOURCE.read_text(encoding="utf-8"))
        late_check.add_listener(config)
        return config

    def test_recovery_default_keeps_private_legacy_listener_and_authority_cluster(self):
        config = self.recovery_source()
        baseline = deepcopy(config)
        recovery_mesh.add_companions(config, RUN_ID)
        explicit_default = deepcopy(baseline)
        recovery_mesh.add_companions(explicit_default, RUN_ID, reserved_fallback=False)
        self.assertEqual(config, explicit_default)
        for name in (PRIVATE, "ci_late_check"):
            self.assertEqual(listener(config, name), listener(baseline, name))
        self.assertEqual(self.authority_cluster(config), self.authority_cluster(baseline))
        original_routes = recovery_mesh.routes(baseline, "ci_browser")
        self.assertEqual(recovery_mesh.routes(config, "ci_browser")[:len(original_routes)], original_routes)
        host, = recovery_mesh.connection_manager(config, "ci_browser")["route_config"]["virtual_hosts"]
        self.assertIn(RESERVED_HEADER, host["request_headers_to_remove"])

    def test_recovery_rejects_a_non_boolean_relay_selector_before_mutation(self):
        config = self.recovery_source()
        baseline = deepcopy(config)
        with self.assertRaisesRegex(ValueError, "E2E_RESERVED_FALLBACK_SELECTOR"):
            recovery_mesh.add_companions(config, RUN_ID, reserved_fallback="true")
        self.assertEqual(config, baseline)

    def authority_cluster(self, config):
        authority, = [
            item for item in config["static_resources"]["clusters"] if item["name"] == "session_authority"
        ]
        return authority

    def test_opt_in_recovery_render_changes_only_the_private_route_and_path_handling(self):
        default = self.recovery_source()
        recovery_mesh.add_companions(default, RUN_ID)
        reserved = self.recovery_source()
        recovery_mesh.add_companions(reserved, RUN_ID, reserved_fallback=True)

        route, deny = recovery_mesh.routes(reserved, PRIVATE)
        self.assertEqual(route, {
            "match": {
                "path": RESERVED_PATH,
                "headers": [
                    {"name": ":method", "string_match": {"exact": "POST"}},
                    {"name": ":path", "string_match": {"exact": RESERVED_PATH}},
                    {"name": "x-envoy-retry-on", "present_match": False},
                    {"name": "x-envoy-retry-grpc-on", "present_match": False},
                    {"name": "x-envoy-max-retries", "present_match": False},
                    {"name": "x-envoy-hedge-on-per-try-timeout", "present_match": False},
                ],
            },
            "route": {"cluster": "session_authority"},
        })
        self.assertEqual(deny, {"match": {"prefix": "/"}, "direct_response": {"status": 404}})
        manager = private_chain(reserved)["filters"][0]["typed_config"]
        self.assertIs(manager["normalize_path"], False)
        self.assertIs(manager["merge_slashes"], False)
        self.assertEqual([entry["name"] for entry in manager["http_filters"]], ["envoy.filters.http.router"])

        downstream = private_chain(reserved)["transport_socket"]["typed_config"]
        self.assertIs(downstream["require_client_certificate"], True)
        self.assertEqual(downstream["common_tls_context"]["validation_context"], {
            "trusted_ca": {"filename": "/app/certs/ca.crt"},
            "match_typed_subject_alt_names": [{"san_type": "DNS", "matcher": {"exact": "ext-authz"}}],
        })
        upstream = self.authority_cluster(reserved)["transport_socket"]["typed_config"]
        self.assertEqual(upstream["sni"], "iam.aiforall-local-full.svc.cluster.local")
        self.assertEqual(upstream["common_tls_context"]["validation_context"], {
            "trusted_ca": {"filename": "/app/certs/ca.crt"},
            "match_typed_subject_alt_names": [{"san_type": "DNS", "matcher": {"exact": upstream["sni"]}}],
        })
        self.assertEqual(upstream["common_tls_context"]["tls_certificates"], [{
            "certificate_chain": {"filename": "/app/certs/envoy-mesh.crt"},
            "private_key": {"filename": "/app/certs/envoy-mesh.key"},
        }])

        # The existing browser deny/scrub, late-check projection, private TLS,
        # and every cluster must survive the real recovery render unchanged.
        manager.pop("normalize_path")
        manager.pop("merge_slashes")
        recovery_mesh.routes(reserved, PRIVATE)[:] = recovery_mesh.routes(default, PRIVATE)
        self.assertEqual(reserved, default)
