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
    def render(self, enabled=True, namespace="aiforall-local-full", omit_image=False, envoy=None, values=None):
        images = {role: "fixture@sha256:" + "b" * 64
                  for role in ("iam", "oauth", "envoy", "idp", "ext-authz")}
        if omit_image:
            del images["ext-authz"]
        if envoy is None:
            envoy = (ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text(encoding="utf-8")
        if values is None:
            values = dict(name="k6-" + "a" * 32, runId="a" * 32, ciEnabled=enabled,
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

    def test_ci_adds_distinct_ext_authz_and_late_check_targets(self):
        items = self.objects()
        self.assertEqual(len(items), 15)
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
            self.assertEqual(env[key]["valueFrom"]["secretKeyRef"],
                             {"name": "k6-" + "a" * 32 + "-replica-env", "key": key})
        self.assertEqual(container["imagePullPolicy"], "Never")
        self.assertIn("tcpSocket", container["readinessProbe"])
        self.assertFalse(container["securityContext"]["allowPrivilegeEscalation"])
        self.assertEqual(container["securityContext"]["capabilities"]["drop"], ["ALL"])

    def test_namespace_and_ext_authz_input_refusals(self):
        self.assertNotEqual(self.render(namespace="default").returncode, 0)
        self.assertNotEqual(self.render(omit_image=True).returncode, 0)

    def test_reserved_projection_reaches_real_helm_and_keeps_direct_iam_legacy(self):
        import campaign
        import recovery_mesh
        from test_scenario_reserved_fixture import NAME, RUN, TOKEN, projection_inputs, settings

        replica, images, iam = projection_inputs()
        values, secrets = campaign.fixture_projection(
            RUN, images, iam, replica, b"fixture-pem", reserve=settings(), reserve_token=TOKEN)
        objects = self.objects(values=values)
        authority = next(item for item in objects if item["kind"] == "Deployment"
                         and item["metadata"]["name"] == NAME + "-iam")
        direct = campaign.direct_iam_fixture(authority, NAME)
        references = []
        for item in [*objects, direct]:
            if item["kind"] != "Deployment":
                continue
            name = item["metadata"]["name"]
            pod = item["spec"]["template"]["spec"]
            for container in [*pod["containers"], *pod.get("initContainers", [])]:
                self.assertNotIn("envFrom", container)
                for entry in container.get("env", []):
                    ref = entry.get("valueFrom", {}).get("secretKeyRef", {})
                    if ref.get("name") == NAME + "-session-fallback":
                        references.append((name, entry["name"], ref["key"]))
            volumes = pod.get("volumes", [])
            for volume in volumes:
                self.assertNotEqual(volume.get("secret", {}).get("secretName"), NAME + "-session-fallback")
                for source in volume.get("projected", {}).get("sources", []):
                    self.assertNotEqual(source.get("secret", {}).get("name"), NAME + "-session-fallback")
            if name in (NAME + "-iam", NAME + "-iam-direct"):
                config, = [volume["secret"] for volume in volumes if volume["name"] == "config"]
                expected = "-iam-reserved-config" if name == NAME + "-iam" else "-iam-config"
                self.assertEqual(config["secretName"], NAME + expected)
            if name == NAME + "-ext-authz":
                worker, = pod["containers"]
                env = {entry["name"]: entry for entry in worker["env"]}
                self.assertFalse(any("LIVENESS" in key for key in env))
                self.assertEqual(env["EXT_AUTHZ_RESERVED_FALLBACK"]["value"], "true")
                self.assertEqual(env["EXT_AUTHZ_RESERVED_FALLBACK_URL"]["valueFrom"]["secretKeyRef"],
                                 {"name": NAME + "-replica-env", "key": "EXT_AUTHZ_RESERVED_FALLBACK_URL"})
                self.assertIn("EXT_AUTHZ_CHECKPOINT_TOKEN", env)
        self.assertCountEqual(references, [
            (NAME + "-iam", "K6_IAM_RESERVED_FALLBACK_TOKEN", "token"),
            (NAME + "-ext-authz", "EXT_AUTHZ_RESERVED_FALLBACK_TOKEN", "token"),
        ])
        self.assertNotIn(TOKEN, json.dumps([*objects, direct]))
        envoy = next(json.loads(item["data"]["envoy.json"]) for item in objects
                     if item["kind"] == "ConfigMap" and "envoy.json" in item["data"])
        self.assertEqual(recovery_mesh.routes(envoy, "ci_session_authority")[0]["match"]["path"],
                         secrets["replica-env"]["EXT_AUTHZ_RESERVED_FALLBACK_URL"].split(":18447")[1])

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
            {"postgres": {"create": True}, "openfga": {"create": False}, "localstack": {"create": False}},
            {"postgres": {"create": False}, "openfga": {"create": True}, "localstack": {"create": True}, "network": {"create": False}},
            {"postgres": {"create": False}, "openfga": {"create": False, "initialize": True},
             "localstack": {"create": False, "initialize": True}, "network": {"create": False}},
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
            self.assertEqual(len(objects), (5, 4, 2)[number])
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

    def test_scoped_openfga_uses_real_backings_and_the_shared_chart_secret_reference(self):
        from types import SimpleNamespace
        from binaries import Refused
        from campaign import Campaign
        from session_replica import SessionReplica

        run_id = "a" * 32
        replica = SessionReplica(run_id, "k6_" + run_id)
        legacy = replica.openfga_backing("a" * 64)
        reserved = replica.openfga_backing("b" * 64, connection_limit=37, networks=("10.244.0.0/16",))

        def helm(tool, args):
            self.assertEqual(tool, "helm")
            result = subprocess.run([HELM, *args], capture_output=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            return result.stdout

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "private").mkdir()
            campaign = Campaign(SimpleNamespace(directory=root, state={}, cli=helm))
            objects = []
            campaign.create = objects.append
            with self.assertRaisesRegex(Refused, "E2E_OPENFGA_BACKING_STAGE"):
                campaign.backings(session_replica=replica, openfga=reserved,
                                  postgres_create=True, openfga_create=True)
            self.assertEqual(objects, [])

            def render_postgres(backing):
                objects.clear()
                campaign.backings(session_replica=replica, openfga=backing,
                                  postgres_create=True, openfga_create=False, localstack_create=False)
                return copy.deepcopy(objects)

            off, on = render_postgres(legacy), render_postgres(reserved)
            def hba(configs):
                return next(item["data"] for item in configs if item["metadata"]["name"] == "kind-local-postgres-tls")

            original = hba(off)["pg_hba.conf"]
            self.assertEqual(hba(on)["pg_hba.conf"], "\n".join(reserved.hba) + "\n" + original)
            hba(on)["pg_hba.conf"] = original
            self.assertEqual(on, off)

            objects.clear()
            campaign.backings(postgres_create=False, openfga_create=True, localstack_create=True, network_create=False)
            deployment = next(item for item in objects if item["kind"] == "Deployment"
                              and item["metadata"]["name"] == "openfga")
            pod = deployment["spec"]["template"]["spec"]
            for container, command in zip(pod["initContainers"] + pod["containers"], ("migrate", "run"), strict=True):
                self.assertEqual(container["args"], [command])
                env = {entry["name"]: entry for entry in container["env"]}
                self.assertEqual(env["OPENFGA_DATASTORE_URI"]["valueFrom"]["secretKeyRef"],
                                 {"name": "openfga-datastore", "key": "uri"})
                self.assertTrue(env.keys().isdisjoint({"OPENFGA_DATASTORE_USERNAME", "OPENFGA_DATASTORE_PASSWORD"}))
            self.assertNotIn("b" * 64, json.dumps(objects))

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
        routes = manager["route_config"]["virtual_hosts"][0]["routes"]
        self.assertEqual(len(routes), 6)
        self.assertEqual(routes[0]["match"]["path"], "/iam/health")
        self.assertEqual(routes[0]["match"]["headers"][0]["string_match"], {"exact": "GET"})
        regex = routes[1]["match"]["safe_regex"]["regex"]
        import re
        for suffix in ("login", "callback", "relink-callback"):
            self.assertIsNotNone(re.fullmatch(regex, "/iam/api/auth/gitlab/" + suffix))
        for suffix in ("link", "relink", "relink-start", "relink-start-alias", "login/extra"):
            self.assertIsNone(re.fullmatch(regex, "/iam/api/auth/gitlab/" + suffix))
        self.assertEqual(routes[3]["match"], {"path": "/iam/api/auth/github/callback",
            "headers": [{"name": ":method", "string_match": {"exact": "GET"}}]})
        self.assertEqual(routes[3]["typed_per_filter_config"], routes[0]["typed_per_filter_config"])
        self.assertEqual(routes[-2]["match"], {"path": "/iam/internal/auth/session-liveness/fallback"})
        self.assertEqual(routes[-2]["direct_response"], {"status": 404})
        self.assertEqual(routes[-2]["typed_per_filter_config"], routes[0]["typed_per_filter_config"])
        self.assertIn("x-iam-session-fallback-token",
                      manager["route_config"]["virtual_hosts"][0]["request_headers_to_remove"])
        self.assertNotIn("typed_per_filter_config", routes[-1])
        filters = manager["http_filters"]
        self.assertEqual([f["name"] for f in filters], ["envoy.filters.http.lua",
                         "envoy.filters.http.ext_authz", "envoy.filters.http.router"])
        self.assertIn('"x-principal-"', filters[0]["typed_config"]["default_source_code"]["inline_string"])
        self.assertFalse(filters[1]["typed_config"]["failure_mode_allow"])
        self.assertEqual(filters[1]["typed_config"]["status_on_error"], {"code": "ServiceUnavailable"})
        self.assertEqual(filters[1]["typed_config"]["http_service"]["server_uri"]["timeout"], "1s")

    def test_upstreams_keep_verified_mtls_and_fixture_iam_remap(self):
        config = self.config()
        clusters = {cluster["name"]: cluster for cluster in config["static_resources"]["clusters"]}
        self.assertEqual(set(clusters), {"iam", "ext_authz", "session_authority"})
        for name, cluster in clusters.items():
            tls = cluster["transport_socket"]["typed_config"]
            self.assertIn("tls_certificates", tls["common_tls_context"])
            context = tls["common_tls_context"]["validation_context"]
            self.assertEqual(context["trusted_ca"]["filename"], "/app/certs/ca.crt")
            expected = "ext-authz" if name == "ext_authz" else "iam.aiforall-local-full.svc.cluster.local"
            self.assertEqual(tls["sni"], expected)
            self.assertEqual(context["match_typed_subject_alt_names"],
                             [{"san_type": "DNS", "matcher": {"exact": expected}}])
        address = clusters["iam"]["load_assignment"]["endpoints"][0]["lb_endpoints"][0]["endpoint"]["address"]["socket_address"]
        self.assertEqual(address["address"], "k6-" + "a" * 32 + "-iam.aiforall-local-full.svc.cluster.local")
        chain = config["static_resources"]["listeners"][1]["filter_chains"][0]
        tls = chain["transport_socket"]["typed_config"]
        self.assertTrue(tls["require_client_certificate"])
        self.assertEqual(tls["common_tls_context"]["validation_context"]["match_typed_subject_alt_names"],
                         [{"san_type": "DNS", "matcher": {"exact": "ext-authz"}}])
        routes = chain["filters"][0]["typed_config"]["route_config"]["virtual_hosts"][0]["routes"]
        self.assertEqual(routes, [
            {"match": {"path": "/iam/internal/auth/session-liveness",
                       "headers": [{"name": ":method", "string_match": {"exact": "POST"}}]},
             "route": {"cluster": "session_authority"}},
            {"match": {"prefix": "/"}, "direct_response": {"status": 404}},
        ])

    def test_late_check_uses_same_filter_deadline_and_real_protected_route(self):
        source = yaml.safe_load((ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text(encoding="utf-8"))
        late_check.add_listener(source)
        items = self.objects(envoy=json.dumps(source))
        rendered = json.loads(items[0]["data"]["envoy.json"])
        baseline, _, trial = rendered["static_resources"]["listeners"]
        normal = baseline["filter_chains"][0]["filters"][0]["typed_config"]
        delayed = trial["filter_chains"][0]["filters"][0]["typed_config"]
        self.assertEqual(trial["address"]["socket_address"]["port_value"], late_check.PORT)
        config = copy.deepcopy(normal["http_filters"][1]["typed_config"])
        config["http_service"]["server_uri"].update(
            uri=f"https://{late_check.RELAY_DNS}:8090/", cluster="late_check")
        self.assertEqual(delayed["http_filters"][1]["typed_config"], config)
        host = delayed["route_config"]["virtual_hosts"][0]
        self.assertIn("x-iam-session-fallback-token", host["request_headers_to_remove"])
        self.assertEqual(host["routes"], [
            {"match": {"path": late_check.PROFILE}, "route": {"cluster": "iam"}},
            {"match": {"prefix": "/"}, "direct_response": {"status": 404}},
        ])


if __name__ == "__main__":
    if not HELM:
        raise SystemExit("Helm is required to run the k6 fixture render gate")
    unittest.main()
