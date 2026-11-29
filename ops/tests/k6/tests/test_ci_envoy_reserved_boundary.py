"""Source-level route checks for the hosted Envoy fixture (no Helm or Envoy)."""

from pathlib import Path
import unittest

import yaml


ENVOY_SOURCE = Path(__file__).resolve().parents[1] / "ci" / "config" / "envoy.yaml"
LEGACY_PATH = "/iam/internal/auth/session-liveness"
RESERVED_PATH = LEGACY_PATH + "/fallback"
RESERVED_HEADER = "x-iam-session-fallback-token"
EXT_AUTHZ = "envoy.filters.http.ext_authz"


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
