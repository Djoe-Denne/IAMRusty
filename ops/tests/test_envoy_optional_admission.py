"""Offline check of the closed optional-auth route exceptions."""

from pathlib import Path
import re
import unittest
from urllib.parse import urlsplit

import yaml

ROOT = Path(__file__).resolve().parents[2]
PROJECT = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
COMPONENT = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
OPTIONAL_ROUTES = {
    "/hive/api/organizations/search": "hive",
    "/manifesto/api/projects": "manifesto",
    f"/manifesto/api/projects/{PROJECT}": "manifesto",
    f"/manifesto/api/projects/{PROJECT}/details": "manifesto",
    f"/manifesto/api/projects/{PROJECT}/components": "manifesto",
    f"/manifesto/api/projects/{PROJECT}/components/{COMPONENT}": "manifesto",
}


def http_connection_manager(config):
    listener, = config["static_resources"]["listeners"]
    chain, = listener["filter_chains"]
    manager, = chain["filters"]
    return manager["typed_config"]


def routes(config):
    host, = http_connection_manager(config)["route_config"]["virtual_hosts"]
    return host["routes"]


class OptionalAdmissionTests(unittest.TestCase):
    def test_static_web_exception_does_not_match_api_or_health_routes(self):
        source = ROOT / "ops/deploy/mesh/envoy.yaml"
        web, = [route for route in routes(yaml.safe_load(source.read_text(encoding="utf-8")))
                if route.get("name") == "web_static"]
        self.assertEqual(web["route"], {"cluster": "web"})
        self.assertCountEqual(web["request_headers_to_remove"], ("authorization", "cookie", "dpop"))
        self.assertTrue(web["typed_per_filter_config"]["envoy.filters.http.ext_authz"]["disabled"])
        header, = web["match"]["headers"]
        self.assertEqual(header["name"], ":method")
        methods = re.compile(header["string_match"]["safe_regex"]["regex"])
        for method in ("GET", "HEAD"):
            self.assertIsNotNone(methods.fullmatch(method))
        for method in ("POST", "PUT", "DELETE", "OPTIONS"):
            self.assertIsNone(methods.fullmatch(method))
        paths = re.compile(web["match"]["safe_regex"]["regex"])
        for path in ("/", "/status", "/status/", "/login", "/login/complete", "/assets/entry.js"):
            self.assertIsNotNone(paths.fullmatch(path), path)
        for path in ("/login/", "/login/unrelated", "/iam/api/me", "/manifesto/api/projects", "/assets-api", "/_web/health"):
            self.assertIsNone(paths.fullmatch(path), path)

    def test_browser_admission_delegates_exact_requests_to_the_correct_authority(self):
        mesh = ROOT / "ops/deploy/mesh/envoy.yaml"
        overlay = ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml"
        kind, = [obj for obj in yaml.safe_load_all(overlay.read_text(encoding="utf-8"))
                 if obj and obj["kind"] == "ConfigMap" and obj["metadata"]["name"] == "envoy-mesh-config"]
        allowed_posts = ("challenge", "password", "github/start", "complete", "mfa")
        for config in (yaml.safe_load(mesh.read_text(encoding="utf-8")),
                       yaml.safe_load(kind["data"]["envoy.yaml"])):
            manager = http_connection_manager(config)
            self.assertIs(manager["use_remote_address"], True)
            self.assertEqual(manager["xff_num_trusted_hops"], 0)
            self.assertIs(manager["skip_xff_append"], False)
            ordered = routes(config)
            post, = [route for route in ordered if route.get("name") == "iam_browser_post"]
            lifecycle, = [route for route in ordered if route.get("name") == "iam_browser_lifecycle"]
            challenge, = [route for route in ordered if route.get("name") == "iam_browser_session_challenge"]
            account, = [route for route in ordered if route.get("name") == "iam_browser_account"]
            private, = [route for route in ordered if route.get("name") == "private_browser_fallback"]
            iam, = [route for route in ordered if route["match"].get("prefix") == "/iam/"]
            self.assertNotIn("typed_per_filter_config", iam)
            for route in (post, lifecycle, account):
                self.assertEqual(route["route"], {"cluster": "iam"})
            self.assertEqual(challenge["route"], {"cluster": "ext_authz", "timeout": "1s"})
            for route, method in ((post, "POST"), (lifecycle, "POST"), (challenge, "POST"), (account, "GET")):
                self.assertLess(ordered.index(route), ordered.index(iam))
                self.assertEqual(route["match"]["headers"], [
                    {"name": ":method", "string_match": {"exact": method}},
                ])
            for route in (post, lifecycle, challenge, private):
                self.assertTrue(route["typed_per_filter_config"]["envoy.filters.http.ext_authz"]["disabled"])
            self.assertNotIn("typed_per_filter_config", account)
            self.assertEqual(post["request_headers_to_remove"], ["authorization"])
            self.assertNotIn("request_headers_to_remove", lifecycle)
            self.assertEqual(challenge["match"]["path"], "/iam/api/browser/session-challenge")
            self.assertEqual(account["match"]["path"], "/iam/api/browser/account")
            self.assertEqual(private["match"]["path"], "/iam/internal/auth/browser-session/fallback")
            self.assertEqual(private["direct_response"], {"status": 404})
            self.assertLess(ordered.index(private), ordered.index(iam))
            authz, = [item["typed_config"] for item in manager["http_filters"]
                      if item["name"] == "envoy.filters.http.ext_authz"]
            self.assertIs(authz["failure_mode_allow"], False)
            self.assertCountEqual(authz["http_service"]["authorization_request"]["allowed_headers"]["patterns"],
                                  [{"exact": name} for name in ("authorization", "cookie", "dpop", "origin", "sec-fetch-site")])
            self.assertCountEqual(authz["http_service"]["authorization_response"]["allowed_upstream_headers"]["patterns"],
                                  [{"exact": name} for name in ("x-principal-iss", "x-principal-sub", "x-principal-browser-session")])
            pattern = re.compile(post["match"]["safe_regex"]["regex"])
            lifecycle_pattern = re.compile(lifecycle["match"]["safe_regex"]["regex"])
            for operation in allowed_posts:
                path = f"/iam/api/browser/{operation}"
                self.assertIsNotNone(pattern.fullmatch(path), path)
                self.assertIsNone(pattern.fullmatch(f"{path}/"))
                self.assertIsNone(lifecycle_pattern.fullmatch(path))
            for operation in ("renew", "logout"):
                path = f"/iam/api/browser/{operation}"
                self.assertIsNone(pattern.fullmatch(path))
                self.assertIsNotNone(lifecycle_pattern.fullmatch(path))
                self.assertIsNone(lifecycle_pattern.fullmatch(f"{path}/"))
            for path in ("/iam/api/browser/account", "/iam/api/browser/session-challenge",
                         "/iam/api/browser/unknown", "/iam/api/me"):
                self.assertIsNone(pattern.fullmatch(path), path)
                self.assertIsNone(lifecycle_pattern.fullmatch(path), path)

    def test_both_envoys_exempt_only_anonymous_optional_reads(self):
        mesh = ROOT / "ops/deploy/mesh/envoy.yaml"
        overlay = ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml"
        kind, = [obj for obj in yaml.safe_load_all(overlay.read_text(encoding="utf-8"))
                 if obj and obj["kind"] == "ConfigMap" and obj["metadata"]["name"] == "envoy-mesh-config"]
        for config in (yaml.safe_load(mesh.read_text(encoding="utf-8")),
                       yaml.safe_load(kind["data"]["envoy.yaml"])):
            ordered = routes(config)
            exceptions = [item for item in ordered if item.get("name", "").startswith("anonymous_optional_")]
            self.assertCountEqual([item["route"]["cluster"] for item in exceptions], ["hive", "manifesto"])
            for item in exceptions:
                method, bearer, proof, cookie = item["match"]["headers"]
                self.assertEqual([method, bearer, proof], [
                    {"name": ":method", "string_match": {"safe_regex": {"google_re2": {}, "regex": "^(GET|HEAD)$"}}},
                    {"name": "authorization", "present_match": False},
                    {"name": "dpop", "present_match": False},
                ])
                self.assertEqual(cookie["name"], "cookie")
                self.assertIs(cookie["treat_missing_header_as_empty"], True)
                self.assertIs(cookie["invert_match"], True)
                requires_check = re.compile(cookie["string_match"]["safe_regex"]["regex"])
                for value in ("__Host-oodhive_session=fixture", "theme=carnet; __Host-oodhive_session=fixture",
                              "__Host-oodhive_session", "__Host-oodhive_session = fixture; theme=carnet",
                              "theme=carnet, __Host-oodhive_session=fixture"):
                    self.assertIsNotNone(requires_check.fullmatch(value))
                for value in ("", "theme=carnet", "other__Host-oodhive_session=fixture"):
                    self.assertIsNone(requires_check.fullmatch(value))
                self.assertTrue(item["typed_per_filter_config"]["envoy.filters.http.ext_authz"]["disabled"])
                cluster = item["route"]["cluster"]
                catchall, = [route for route in ordered if route["match"].get("prefix") == f"/{cluster}/"]
                self.assertLess(ordered.index(item), ordered.index(catchall))
                self.assertNotIn("typed_per_filter_config", catchall)

                def matches(url):
                    path = urlsplit(url).path
                    spec = item["match"]
                    if "path" in spec:
                        return spec["path"] == path
                    return re.fullmatch(spec["safe_regex"]["regex"], path) is not None

                for path, service in OPTIONAL_ROUTES.items():
                    self.assertEqual(matches(path + "?test=1"), cluster == service, path)
                    self.assertFalse(matches(path + "/extra/" + PROJECT), path)
                for protected in (f"/hive/api/organizations/{PROJECT}", "/hive/api/organizations",
                                  f"/manifesto/api/projects/{PROJECT}/members",
                                  f"/manifesto/api/projects/{PROJECT}/bindings/{COMPONENT}",
                                  "/iam/api/me", "/telegraph/api/notifications"):
                    self.assertFalse(matches(protected), protected)


if __name__ == "__main__":
    unittest.main()
