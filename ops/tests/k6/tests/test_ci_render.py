"""Real Helm rendering of the opt-in disposable CI profile, no cluster needed."""
import json
import os
import copy
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import yaml

ROOT = Path(__file__).resolve().parents[4]
HELM = shutil.which(os.environ.get("AIFORALL_HELM") or "helm")
CHART = ROOT / "ops/tests/k6/ci/chart"
sys.path.insert(0, str(CHART.parent))
import late_check


@unittest.skipUnless(HELM, "existing Helm required; skip is not a CI qualification")
class CiRenderTests(unittest.TestCase):
    def render(self, enabled=True, namespace="aiforall-local-full", omit_image=False, envoy=None, mail=False):
        images = {role: "fixture@sha256:" + "b" * 64
                  for role in ("iam", "oauth", "envoy", "idp", "ext-authz")}
        if omit_image:
            del images["ext-authz"]
        if envoy is None:
            envoy = (ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text(encoding="utf-8")
        values = dict(name="k6-" + "a" * 32, runId="a" * 32, ciEnabled=enabled, mailEnabled=mail,
                      images=images, simulatorSource="# fixture", envoySource=envoy, lateCheckSource="# relay")
        with tempfile.TemporaryDirectory(prefix="k6-ci-render-") as directory:
            path = Path(directory) / "values.json"
            path.write_text(json.dumps(values), encoding="utf-8")
            return subprocess.run([str(HELM), "template", "ci", str(CHART),
                                   "--namespace", namespace, "-f", str(path)],
                                  capture_output=True, text=True, timeout=30)

    def objects(self, **kwargs):
        result = self.render(**kwargs)
        self.assertEqual(result.returncode, 0, result.stderr)
        # Helm adds a known YAML document/source preamble. Strip only that
        # exact envelope, never search for a JSON suffix in diagnostic output.
        prefix = "---\n# Source: k6-e2e-fixtures/templates/fixtures.yaml\n"
        self.assertTrue(result.stdout.startswith(prefix))
        return json.loads(result.stdout[len(prefix):])["items"]

    def test_base_fixture_inventory_stays_unchanged(self):
        items = self.objects(enabled=False)
        self.assertEqual(len(items), 10)
        self.assertFalse(any(item["metadata"]["name"] in ("iam", "ext-authz") for item in items))

    def test_delivery_capability_and_public_key_are_opt_in_and_exclusive_to_iam(self):
        prefix = "k6-" + "a" * 32
        for mail in (False, True):
            items = self.objects(mail=mail)
            self.assertEqual(len(items), 17)
            self.assertNotIn("delivery-private", str(items))
            for deployment in (obj for obj in items if obj["kind"] == "Deployment"):
                spec = deployment["spec"]["template"]["spec"]
                if not mail or deployment["metadata"]["name"] != prefix + "-iam":
                    self.assertNotIn("IAM_DELIVERY_PUBLIC_KEY", str(spec))
                    self.assertNotIn("IAM_INTERNAL_TELEGRAPH_SAN", str(spec))
                    self.assertNotIn(prefix + "-reset-delivery", str(spec))
                    continue
                main, = spec["containers"]
                env = {entry["name"]: entry for entry in main["env"]}
                self.assertEqual(env["IAM_DELIVERY_PUBLIC_KEY"]["valueFrom"]["secretKeyRef"],
                                 {"name": prefix + "-delivery-public", "key": "key"})
                self.assertNotIn("IAM_RESET_DELIVERY_TOKEN_FILE", env)
                self.assertEqual(env["IAM_INTERNAL_TELEGRAPH_SAN"]["valueFrom"]["secretKeyRef"],
                                 {"name": prefix + "-iam-env", "key": "IAM_INTERNAL_TELEGRAPH_SAN"})
                self.assertNotIn("reset", {v["name"] for v in spec["volumes"]})
                self.assertNotIn("reset", {m["name"] for m in main["volumeMounts"]})

    def test_only_iam_reserves_the_two_password_workspaces(self):
        limits = {container["name"]: container["resources"]["limits"]["memory"]
                  for item in self.objects() if item["kind"] == "Deployment"
                  for container in item["spec"]["template"]["spec"]["containers"]
                  if container["name"] in {"iam", "oauth", "envoy", "idp"}}
        self.assertEqual(limits, {"iam": "1536Mi", "oauth": "512Mi", "envoy": "512Mi", "idp": "512Mi"})

    def test_ci_adds_distinct_organization_and_browser_check_targets(self):
        items = self.objects()
        self.assertEqual(len(items), 17)
        alias = next(item for item in items if item["metadata"]["name"] == "iam")
        self.assertEqual(alias["spec"]["selector"], {
            "aiforall.dev/k6-run": "a" * 32, "aiforall.dev/k6-role": "iam"})
        deployment = next(item for item in items if item["kind"] == "Deployment"
                          and item["metadata"]["name"].endswith("-ext-authz"))
        pod = deployment["spec"]["template"]["spec"]
        self.assertFalse(pod["automountServiceAccountToken"])
        self.assertTrue(pod["securityContext"]["runAsNonRoot"])
        container = pod["containers"][0]
        env = {entry["name"]: entry for entry in container["env"]}
        self.assertEqual(env["EXT_AUTHZ_JWKS_URL"]["value"],
                         "https://iam.aiforall-local-full.svc.cluster.local:8443/iam/.well-known/jwks.json")
        self.assertEqual(env["EXT_AUTHZ_AUDIENCE"]["value"], "aiforall")
        for key in ("EXT_AUTHZ_REPLICA_DSN", "EXT_AUTHZ_CHECKPOINT_TOKEN", "K6_EXT_AUTHZ_LIVENESS_TOKEN"):
            self.assertNotIn(key, env)
        self.assertEqual(container["imagePullPolicy"], "Never")
        self.assertIn("tcpSocket", container["readinessProbe"])
        self.assertFalse(container["securityContext"]["allowPrivilegeEscalation"])
        self.assertEqual(container["securityContext"]["capabilities"]["drop"], ["ALL"])
        self.assertNotIn("EXT_AUTHZ_BROWSER_ORIGIN", env)
        browser = next(item for item in items if item["kind"] == "Deployment"
                       and item["metadata"]["name"].endswith("-browser-check"))
        browser_container = browser["spec"]["template"]["spec"]["containers"][0]
        self.assertEqual(browser_container["image"], container["image"])
        browser_env = {entry["name"]: entry for entry in browser_container["env"]}
        self.assertEqual(browser_env["EXT_AUTHZ_BROWSER_ORIGIN"]["value"], "https://127.0.0.1:18443")
        self.assertNotIn("EXT_AUTHZ_LIVENESS_URL", browser_env)
        for key in ("EXT_AUTHZ_REPLICA_DSN", "EXT_AUTHZ_CHECKPOINT_URL", "EXT_AUTHZ_RESERVED_FALLBACK_URL"):
            self.assertEqual(browser_env[key]["valueFrom"]["secretKeyRef"],
                             {"name": "k6-" + "a" * 32 + "-browser-check-env", "key": key})
        for retired in ("EXT_AUTHZ_CHECKPOINT_TOKEN", "EXT_AUTHZ_RESERVED_FALLBACK_TOKEN"):
            self.assertNotIn(retired, browser_env)
        for role_env in (env, browser_env):
            self.assertEqual(role_env["EXT_AUTHZ_ADMISSION_REDIS_URL"]["value"],
                             "rediss://redis.aiforall-local-full.svc.cluster.local:6379")
            self.assertEqual(role_env["EXT_AUTHZ_ADMISSION_REDIS_PASSWORD_FILE"]["value"],
                             "/app/admission/password")
            self.assertEqual(role_env["EXT_AUTHZ_ADMISSION_KEY_FILE"]["value"], "/app/admission/key")
            self.assertEqual(role_env["EXT_AUTHZ_ADMISSION_REDIS_CA_FILE"]["value"], "/app/certs/ca.crt")
        iam_dep = next(item for item in items if item["kind"] == "Deployment"
                       and item["metadata"]["name"].endswith("-iam"))
        iam_env = {entry["name"]: entry for entry in iam_dep["spec"]["template"]["spec"]["containers"][0]["env"]}
        self.assertEqual(iam_env["IAM_ADMISSION_REDIS_URL"]["value"],
                         "rediss://redis.aiforall-local-full.svc.cluster.local:6379")
        self.assertEqual(iam_env["IAM_ADMISSION_KEY_FILE"]["value"], "/app/admission/key")

    def test_namespace_and_ext_authz_input_refusals(self):
        self.assertNotEqual(self.render(namespace="default").returncode, 0)
        self.assertNotEqual(self.render(omit_image=True).returncode, 0)

    def test_envoy_fixture_rewrites_only_the_closed_iam_destination(self):
        source = yaml.safe_load((ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text(encoding="utf-8"))
        config = next(item for item in self.objects() if item["kind"] == "ConfigMap" and "envoy.json" in item["data"])
        loaded = json.loads(config["data"]["envoy.json"])
        expected = copy.deepcopy(source)

        def iam(value):
            return next(item for item in value["static_resources"]["clusters"] if item["name"] == "iam")

        def socket(value):
            return iam(value)["load_assignment"]["endpoints"][0]["lb_endpoints"][0]["endpoint"]["address"]["socket_address"]

        socket(expected)["address"] = "k6-" + "a" * 32 + "-iam.aiforall-local-full.svc.cluster.local"
        self.assertEqual(loaded, expected)
        for variant in ("external-admin", "dynamic", "no-iam", "two-iam", "foreign-iam"):
            with self.subTest(variant=variant):
                value = copy.deepcopy(source)
                if variant == "external-admin":
                    value["admin"]["address"]["socket_address"]["address"] = "0.0.0.0"
                elif variant == "dynamic":
                    value["dynamic_resources"] = {}
                elif variant == "no-iam":
                    value["static_resources"]["clusters"].remove(iam(value))
                elif variant == "two-iam":
                    value["static_resources"]["clusters"].append(iam(value))
                else:
                    socket(value)["address"] = "foreign.invalid"
                self.assertNotEqual(self.render(envoy=json.dumps(value)).returncode, 0)

    def test_ci_backing_stages_are_closed_and_non_overlapping(self):
        values = yaml.safe_load((ROOT / "ops/tests/k6/ci/values.yaml").read_text())
        selections = [
            {"postgres": {"create": True}, "openfga": {"create": False}, "localstack": {"create": False}, "redis": {"create": False}},
            {"postgres": {"create": False}, "openfga": {"create": True}, "localstack": {"create": True}, "redis": {"create": True}, "network": {"create": False}},
            {"postgres": {"create": False}, "openfga": {"create": False, "initialize": True},
             "localstack": {"create": False, "initialize": True}, "redis": {"create": False}, "network": {"create": False}},
        ]
        seen = set()
        for number, overrides in enumerate(selections):
            current = copy.deepcopy(values)
            for group, settings in overrides.items():
                current[group].update(settings)
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "values.json"
                path.write_text(json.dumps(current))
                result = subprocess.run([str(HELM), "template", "k6-ci", str(ROOT / "ops/deploy/charts/kind-minimal"),
                                         "--namespace", "aiforall-local-full", "-f", str(path)],
                                        capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            objects = [item for item in yaml.safe_load_all(result.stdout) if item]
            self.assertEqual(len(objects), (12, 8, 2)[number])
            if number == 0:
                policies = {item["metadata"]["name"]: item for item in objects if item["kind"] == "NetworkPolicy"}
                self.assertEqual(
                    set(policies),
                    {
                        "kind-local-native-egress",
                        "kind-local-openfga-ingress",
                        "kind-local-postgres-ingress",
                        "kind-local-redis-ingress",
                        "kind-local-openbao-ingress",
                        "kind-local-platform-services-ingress",
                        "kind-local-apparatus-ingress",
                        "kind-local-plugin-lazaret-ingress",
                    },
                )
                for name, policy in policies.items():
                    if name == "kind-local-plugin-lazaret-ingress":
                        continue
                    for rule in policy["spec"].get("ingress", []):
                        self.assertFalse(any(
                            src.get("namespaceSelector", {}).get("matchLabels", {}).get("kubernetes.io/metadata.name")
                            == "aiforall-local-plugins"
                            for src in rule.get("from", [])
                        ))
                lazaret_spec = policies["kind-local-plugin-lazaret-ingress"]["spec"]
                self.assertEqual(lazaret_spec["podSelector"]["matchLabels"], {
                    "app.kubernetes.io/name": "lazaret",
                    "aiforall.dev/kind-minimal": "true",
                })
                self.assertEqual(lazaret_spec["ingress"], [{
                    "from": [{"namespaceSelector": {"matchLabels": {
                        "kubernetes.io/metadata.name": "aiforall-local-plugins",
                    }}}],
                    "ports": [{"protocol": "TCP", "port": 8080}],
                }])
            identities = {(item["kind"], item["metadata"]["name"]) for item in objects}
            self.assertFalse(identities & seen)
            seen |= identities
            for item in objects:
                self.assertEqual(item["metadata"]["namespace"], "aiforall-local-full")
                if item["kind"] in ("Deployment", "Job"):
                    pod = item["spec"]["template"]["spec"]
                    self.assertFalse(pod["automountServiceAccountToken"])
                    for container in pod.get("containers", []) + pod.get("initContainers", []):
                        self.assertRegex(container["image"], r"@sha256:[a-f0-9]{64}$")

    def config(self):
        items = self.objects()
        return json.loads(items[0]["data"]["envoy.json"])

    def test_browser_tls_and_exact_route_exemptions(self):
        config = self.config()
        self.assertEqual(config["admin"]["address"]["socket_address"]["address"], "127.0.0.1")
        chain = config["static_resources"]["listeners"][0]["filter_chains"][0]
        tls = chain["transport_socket"]["typed_config"]
        self.assertFalse(tls["require_client_certificate"])
        self.assertIn("tls_certificates", tls["common_tls_context"])
        manager = chain["filters"][0]["typed_config"]
        public, = manager["route_config"]["virtual_hosts"]
        self.assertIn("x-iam-session-fallback-token", public["request_headers_to_remove"])
        routes = public["routes"]
        self.assertEqual(routes[0]["match"]["path"], "/iam/health")
        self.assertEqual(routes[0]["match"]["headers"][0]["string_match"], {"exact": "GET"})
        import re
        for path in ("/iam/api/auth/gitlab/login", "/iam/api/auth/gitlab/signup-callback",
                     "/iam/api/auth/login", "/iam/api/auth/complete-registration", "/iam/api/token/refresh"):
            self.assertFalse(any(match.get("path") == path or
                                 re.fullmatch(match.get("safe_regex", {}).get("regex", ""), path)
                                 for match in (route["match"] for route in routes[:-1])))
        for suffix in ("callback", "signup-callback"):
            path = "/iam/api/auth/github/" + suffix
            github_callback = next(route for route in routes if route["match"].get("path") == path)
            self.assertEqual(github_callback["match"], {"path": path,
                 "headers": [{"name": ":method", "string_match": {"exact": "GET"}}]})
            self.assertEqual(github_callback["typed_per_filter_config"], routes[0]["typed_per_filter_config"])
        verify_routes = [route for route in routes if route["match"].get("path") == "/iam/api/auth/verify"]
        self.assertEqual(len(verify_routes), 1)
        self.assertEqual(
            verify_routes[0]["match"]["headers"],
            [{"name": ":method", "string_match": {"exact": "POST"}}],
        )
        iam = routes[-1]
        exemption = routes[0]["typed_per_filter_config"]
        self.assertIs(exemption["envoy.filters.http.ext_authz"]["disabled"], True)
        path = "/iam/internal/auth/browser-session/fallback"
        deny = next(route for route in routes if route["match"].get("path") == path)
        self.assertEqual(deny, {"match": {"path": path}, "direct_response": {"status": 404},
                                "typed_per_filter_config": exemption})
        self.assertEqual(iam["match"], {"prefix": "/iam/"})
        self.assertEqual(iam["route"]["cluster"], "iam")
        self.assertNotIn("typed_per_filter_config", routes[-1])
        filters = manager["http_filters"]
        self.assertEqual([f["name"] for f in filters], ["envoy.filters.http.buffer", "envoy.filters.http.lua",
                          "envoy.filters.http.ext_authz", "oodhive.browser_authz", "envoy.filters.http.router"])
        self.assertEqual(filters[0]["typed_config"]["max_request_bytes"], 16384)
        self.assertEqual(manager["common_http_protocol_options"]["headers_with_underscores_action"], "REJECT_REQUEST")
        self.assertCountEqual(public["domains"], ["localhost", "127.0.0.1", "envoy-mesh"])
        self.assertIn('"x-principal-"', filters[1]["typed_config"]["default_source_code"]["inline_string"])
        for check in filters[2:4]:
            self.assertFalse(check["typed_config"]["failure_mode_allow"])
            self.assertEqual(check["typed_config"]["status_on_error"], {"code": "ServiceUnavailable"})
            self.assertEqual(check["typed_config"]["http_service"]["server_uri"]["timeout"], "1s")
        self.assertTrue(public["typed_per_filter_config"]["oodhive.browser_authz"]["disabled"])
        challenge = next(route for route in routes
                         if route["match"].get("path") == "/iam/api/browser/session-challenge")
        self.assertEqual(challenge["route"]["cluster"], "browser_check")
        self.assertEqual(challenge["typed_per_filter_config"], exemption)
        browser_only = [route for route in routes if "oodhive.browser_authz" in route.get("typed_per_filter_config", {})]
        password_change = "/iam/api/auth/password/reset-authenticated"
        resources = [
            ("GET", "/iam/api/browser/account"),
            ("POST", password_change),
            ("POST", "/iam/api/me/email-verification/request"),
            ("POST", "/iam/api/me/lifecycle/suspend"),
            ("POST", "/iam/api/me/totp/enrollment"),
            ("DELETE", "/iam/api/me/totp/enrollment/00000000-0000-4000-8000-000000000001"),
        ]
        self.assertEqual(len(browser_only), len(resources))
        for route, (method, path) in zip(browser_only, resources):
            match = route["match"]
            self.assertEqual(match["headers"], [{"name": ":method", "string_match": {"exact": method}}])
            if path == password_change:
                self.assertEqual(match["path"], path)
            else:
                self.assertRegex(path, match["safe_regex"]["regex"])
                if path.endswith("/email-verification/request"):
                    self.assertRegex("/iam/api/me/email-verification/confirm", match["safe_regex"]["regex"])
            self.assertEqual(route["route"]["cluster"], "iam")
            overrides = route["typed_per_filter_config"]
            self.assertTrue(overrides["envoy.filters.http.ext_authz"]["disabled"])
            self.assertEqual(overrides["oodhive.browser_authz"]["check_settings"], {})

    def test_upstreams_keep_verified_mtls_and_fixture_iam_remap(self):
        config = self.config()
        clusters = {cluster["name"]: cluster for cluster in config["static_resources"]["clusters"]}
        self.assertEqual(set(clusters), {"iam", "ext_authz", "browser_check", "web"})
        web = clusters.pop("web")
        self.assertEqual(web["type"], "STATIC")
        self.assertEqual(web["load_assignment"], {"cluster_name": "web", "endpoints": [
            {"lb_endpoints": [{"endpoint": {"address": {"socket_address": {
                "address": "127.0.0.1", "port_value": 8085}}}}]}]})
        manager = config["static_resources"]["listeners"][0]["filter_chains"][0]["filters"][0]["typed_config"]
        routes = manager["route_config"]["virtual_hosts"][0]["routes"]
        pages = [route for route in routes if route.get("route", {}).get("cluster") == "web"]
        self.assertEqual(len(pages), 5)
        protection, = (route["match"]["safe_regex"]["regex"] for route in pages
                       if "organizations" in route["match"].get("safe_regex", {}).get("regex", ""))
        for path in ("/organizations", "/organizations/af14e2e8-0c55-465b-9a7e-9880669aa033"):
            self.assertRegex(path, protection)
        for path in ("/organizations/unknown", "/organizations/af14e2e8-0c55-465b-9a7e-9880669aa033/keys",
                     "/hive/api/organizations"):
            self.assertNotRegex(path, protection)
        administration, = (route["match"]["safe_regex"]["regex"] for route in pages
                           if "work-connections" in route["match"].get("safe_regex", {}).get("regex", ""))
        for path in ("/work-connections", "/work-connections/test/complete",
                     "/work-connections/af14e2e8-0c55-465b-9a7e-9880669aa033"):
            self.assertRegex(path, administration)
        for path in ("/work-connections/unknown", "/work-connections/test/complete/extra",
                     "/iam/api/browser/enterprise/test/start"):
            self.assertNotRegex(path, administration)
        for route in pages:
            self.assertEqual(route["match"]["headers"], [{"name": ":method", "string_match": {"exact": "GET"}}])
            self.assertEqual(set(route["request_headers_to_remove"]),
                             {"cookie", "authorization", "dpop", "x-iam-internal-token"})
        for name, cluster in clusters.items():
            tls = cluster["transport_socket"]["typed_config"]
            self.assertIn("tls_certificates", tls["common_tls_context"])
            self.assertEqual(tls["common_tls_context"].get("tls_params"), {
                "tls_minimum_protocol_version": "TLSv1_3",
                "tls_maximum_protocol_version": "TLSv1_3",
            })
            context = tls["common_tls_context"]["validation_context"]
            self.assertEqual(context["trusted_ca"]["filename"], "/app/certs/ca.crt")
            expected = {"ext_authz": "ext-authz", "browser_check": "browser-check"}.get(
                name, "iam.aiforall-local-full.svc.cluster.local")
            self.assertEqual(tls["sni"], expected)
            self.assertEqual(context["match_typed_subject_alt_names"],
                             [{"san_type": "DNS", "matcher": {"exact": expected}}])
        address = clusters["iam"]["load_assignment"]["endpoints"][0]["lb_endpoints"][0]["endpoint"]["address"]["socket_address"]
        self.assertEqual(address["address"], "k6-" + "a" * 32 + "-iam.aiforall-local-full.svc.cluster.local")
        self.assertEqual(len(config["static_resources"]["listeners"]), 1)

    def test_late_check_uses_same_filter_deadline_and_real_protected_route(self):
        source = yaml.safe_load((ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text(encoding="utf-8"))
        late_check.add_listener(source)
        items = self.objects(envoy=json.dumps(source))
        rendered = json.loads(items[0]["data"]["envoy.json"])
        baseline, trial = rendered["static_resources"]["listeners"]
        normal = baseline["filter_chains"][0]["filters"][0]["typed_config"]
        delayed = trial["filter_chains"][0]["filters"][0]["typed_config"]
        self.assertEqual(trial["address"]["socket_address"]["port_value"], late_check.PORT)
        self.assertEqual(delayed["http_filters"][0], normal["http_filters"][0])
        config = copy.deepcopy(normal["http_filters"][2]["typed_config"])
        config["http_service"]["server_uri"].update(
            uri=f"https://{late_check.RELAY_DNS}:8090/", cluster="late_check")
        self.assertEqual(delayed["http_filters"][2]["typed_config"], config)
        self.assertTrue(delayed["route_config"]["virtual_hosts"][0]["typed_per_filter_config"]
                        ["oodhive.browser_authz"]["disabled"])
        route = delayed["route_config"]["virtual_hosts"][0]["routes"][0]
        self.assertEqual(route, {"match": {"path": late_check.PROFILE}, "route": {"cluster": "iam"}})


if __name__ == "__main__":
    if not HELM:
        raise SystemExit("Helm is required to run the k6 fixture render gate")
    unittest.main()
