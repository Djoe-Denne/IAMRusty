"""Offline configuration regressions, not evidence of an Envoy TLS handshake.

Envoy v1.31.2 common.proto defines match_typed_subject_alt_names. Identities
come from the certificate generators, independently of SNI or DNS routing.
The real same-CA/wrong-name control remains a separate runtime gate.
"""
import re
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
SHORT_NAMES = {
    "ext_authz": "ext-authz", "iam": "iam-service", "hive": "hive-service",
    "telegraph": "telegraph-service", "manifesto": "manifesto-service",
    "web": "web",
}
KIND_NAMES = {
    "ext_authz": "ext-authz.aiforall-gateway.svc.cluster.local",
    "web": "web.aiforall-gateway.svc.cluster.local",
    **{name: name + ".aiforall-platform.svc.cluster.local"
       for name in ("iam", "hive", "telegraph", "manifesto")},
}


class UpstreamServerIdentityTests(unittest.TestCase):
    def assert_identities(self, config, expected):
        clusters = config["static_resources"]["clusters"]
        self.assertCountEqual([cluster["name"] for cluster in clusters], expected)
        for cluster in clusters:
            with self.subTest(cluster=cluster["name"]):
                socket = cluster["transport_socket"]
                self.assertEqual(socket["name"], "envoy.transport_sockets.tls")
                tls = socket["typed_config"]
                self.assertEqual(tls["@type"],
                                 "type.googleapis.com/envoy.extensions.transport_sockets.tls.v3.UpstreamTlsContext")
                self.assertFalse(tls.get("auto_sni_san_validation", False))
                self.assertFalse(cluster.get("upstream_http_protocol_options", {}).get("auto_san_validation", False))
                common = tls["common_tls_context"]
                self.assertEqual(common.get("tls_params"), {
                    "tls_minimum_protocol_version": "TLSv1_3",
                    "tls_maximum_protocol_version": "TLSv1_3",
                })
                self.assertEqual(common["tls_certificates"], [{
                    "certificate_chain": {"filename": "/etc/envoy/certs/envoy-mesh.crt"},
                    "private_key": {"filename": "/etc/envoy/certs/envoy-mesh.key"},
                }])
                # Exact dictionary also excludes permissive validation overrides,
                # generic localhost SANs, untyped matchers and OR alternatives.
                self.assertEqual(common["validation_context"], {
                    "trusted_ca": {"filename": "/etc/envoy/certs/ca.crt"},
                    "match_typed_subject_alt_names": [{
                        "san_type": "DNS", "matcher": {"exact": expected[cluster["name"]]},
                    }],
                })

    def envoy_config(self, objects):
        configs = [obj for obj in objects if obj and obj["kind"] == "ConfigMap"
                   and obj["metadata"]["name"] == "envoy-mesh-config"]
        self.assertEqual(len(configs), 1)
        return yaml.safe_load(configs[0]["data"]["envoy.yaml"])

    def test_compose_clusters_require_their_server_dns_identity(self):
        config = yaml.safe_load((ROOT / "ops/deploy/mesh/envoy.yaml").read_text(encoding="utf-8"))
        clusters = config["static_resources"]["clusters"]
        web, = [cluster for cluster in clusters if cluster["name"] == "web"]
        endpoint = web["load_assignment"]["endpoints"][0]["lb_endpoints"][0]["endpoint"]
        self.assertEqual(endpoint["address"]["socket_address"], {"address": "web", "port_value": 8085})
        self.assert_identities(config, SHORT_NAMES)

    def test_kind_clusters_require_their_server_dns_identity(self):
        source = ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml"
        kind_without_web = {k: v for k, v in KIND_NAMES.items() if k != "web"}
        self.assert_identities(self.envoy_config(yaml.safe_load_all(source.read_text(encoding="utf-8"))), kind_without_web)

    def test_expected_identities_are_issued_by_certificate_generators(self):
        source = (ROOT / "ops/scripts/generate-platform-mesh-certs.sh").read_text(encoding="utf-8")
        issued = dict(
            re.findall(
                r'^issue_workload "([^"]+)" "\$CERTS" "([^"]+)"$',
                source,
                re.MULTILINE,
            )
        )
        self.assertIn('san="DNS:$name"', source)
        for cluster, short in SHORT_NAMES.items():
            with self.subTest(cluster=cluster):
                self.assertEqual(issued[short], "DNS:" + KIND_NAMES[cluster])

    def public_configs(self):
        return {
            "compose": yaml.safe_load((ROOT / "ops/deploy/mesh/envoy.yaml").read_text(encoding="utf-8")),
            "kind-mesh": self.envoy_config(
                yaml.safe_load_all((ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml").read_text(encoding="utf-8"))
            ),
            "k6-ci": yaml.safe_load((ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text(encoding="utf-8")),
        }

    def test_public_hosts_and_request_limits_precede_all_authentication(self):
        for label, config in self.public_configs().items():
            listeners = config["static_resources"]["listeners"]
            self.assertTrue(listeners)
            for listener in listeners:
                for chain in listener["filter_chains"]:
                    with self.subTest(config=label, listener=listener["name"]):
                        manager, = chain["filters"]
                        hcm = manager["typed_config"]
                        self.assertEqual(hcm.get("common_http_protocol_options", {}).get(
                            "headers_with_underscores_action"), "REJECT_REQUEST")
                        self.assertEqual(hcm["request_timeout"], "15s")
                        self.assertEqual(hcm["stream_idle_timeout"], "30s")
                        routes = hcm["route_config"]
                        self.assertTrue(routes["ignore_port_in_host_matching"])
                        host, = routes["virtual_hosts"]
                        self.assertCountEqual(host["domains"], ["localhost", "127.0.0.1", "envoy-mesh"])
                        filters = hcm["http_filters"]
                        self.assertEqual(filters[0], {
                            "name": "envoy.filters.http.buffer",
                            "typed_config": {
                                "@type": "type.googleapis.com/envoy.extensions.filters.http.buffer.v3.Buffer",
                                "max_request_bytes": 16 * 1024,
                            },
                        })
                        for item in [host, *host["routes"]]:
                            self.assertNotIn("envoy.filters.http.buffer", item.get("typed_per_filter_config", {}))
                            self.assertNotIn("idle_timeout", item.get("route", {}))

    def test_public_listeners_enforce_path_normalization_header_stripping_and_internal_404s(self):
        configs = self.public_configs()
        self.assertIn("admin", configs["compose"])
        self.assertIn("admin", configs["k6-ci"])
        required_stripped = {
            "x-iam-session-fallback-token",
            "x-iam-checkpoint-token",
            "x-iam-reset-delivery-token",
            "x-iam-internal-token",
            "x-oodhive-client-asn",
            "x-oodhive-client-ja4",
        }
        required_denied_prefixes = {
            "/iam/internal/auth/",
            "/iam/internal/organizations/",
            "/iam/internal/reset-delivery/",
            "/iam/internal/",
            "/iam/_internal/",
            "/hive/internal/",
            "/manifesto/internal/",
            "/telegraph/internal/",
            "/iam/mesh/",
        }
        companion_denied_prefixes = {
            "/hive/internal/authorization/",
            "/manifesto/internal/authorization/",
        }
        for label, config in configs.items():
            with self.subTest(config=label):
                if "admin" in config:
                    self.assertEqual(
                        config["admin"]["address"]["socket_address"]["address"],
                        "127.0.0.1",
                    )
                for listener in config["static_resources"]["listeners"]:
                    hcm = listener["filter_chains"][0]["filters"][0]["typed_config"]
                    tls = listener["filter_chains"][0]["transport_socket"]["typed_config"]
                    self.assertIn(
                        tls["common_tls_context"].get("tls_params", {}).get("tls_minimum_protocol_version"),
                        {"TLSv1_2", "TLSv1_3"},
                    )
                    self.assertIs(hcm.get("normalize_path"), True)
                    self.assertIs(hcm.get("merge_slashes"), True)
                    self.assertEqual(
                        hcm.get("path_with_escaped_slashes_action"),
                        "UNESCAPE_AND_REDIRECT",
                    )
                    vhost = hcm["route_config"]["virtual_hosts"][0]
                    stripped = set(vhost.get("request_headers_to_remove", ()))
                    self.assertTrue(required_stripped <= stripped, f"{label} missing {required_stripped - stripped}")
                    added = {
                        item["header"]["key"].lower(): item["header"]["value"]
                        for item in vhost.get("response_headers_to_add", ())
                    }
                    self.assertIn("strict-transport-security", added)
                    routes = vhost["routes"]
                    iam_catchall_idx = next(
                        idx for idx, route in enumerate(routes)
                        if route.get("match") == {"prefix": "/iam/"}
                    )
                    denied_prefixes = {
                        route["match"].get("prefix")
                        for route in routes[:iam_catchall_idx]
                        if route.get("direct_response", {}).get("status") == 404
                    }
                    expected_denied = (
                        required_denied_prefixes | companion_denied_prefixes
                        if label in ("compose", "kind-mesh")
                        else required_denied_prefixes
                    )
                    self.assertTrue(
                        expected_denied <= denied_prefixes,
                        f"{label} missing 404 prefixes {expected_denied - denied_prefixes}",
                    )
                    browser_authz_filters = [
                        f for f in hcm["http_filters"]
                        if f["name"] in ("envoy.filters.http.ext_authz", "oodhive.browser_authz")
                    ]
                    upstream_patterns = {
                        p["exact"]
                        for f in browser_authz_filters
                        for p in f["typed_config"]["http_service"]["authorization_response"][
                            "allowed_upstream_headers"
                        ]["patterns"]
                    }
                    self.assertIn("x-principal-step-up-verified-at", upstream_patterns, label)
                    verify_routes = [
                        r for r in routes[:iam_catchall_idx]
                        if (
                            r.get("match", {}).get("path") == "/iam/api/auth/verify"
                            or re.fullmatch(
                                r.get("match", {}).get("safe_regex", {}).get("regex", ""),
                                "/iam/api/auth/verify",
                            )
                        )
                    ]
                    self.assertEqual(len(verify_routes), 1, f"{label} must expose single POST /iam/api/auth/verify")
                    self.assertEqual(
                        verify_routes[0]["match"]["headers"],
                        [{"name": ":method", "string_match": {"exact": "POST"}}],
                        f"{label} must restrict /iam/api/auth/verify to POST only (F-8)",
                    )

    def test_kind_mesh_deployments_enforce_readonly_root_filesystem(self):
        for rel in (
            "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml",
            "ops/deploy/apps/overlays/kind-mesh/ext-authz.yaml",
            "ops/deploy/apps/overlays/kind-mesh/platform-services.yaml",
        ):
            docs = [d for d in yaml.safe_load_all((ROOT / rel).read_text(encoding="utf-8")) if d]
            deployments = [d for d in docs if d.get("kind") == "Deployment"]
            self.assertTrue(deployments, rel)
            for dep in deployments:
                pod = dep["spec"]["template"]["spec"]
                for container in pod["containers"] + pod.get("initContainers", []):
                    label = f"{rel}:{dep['metadata']['name']}/{container['name']}"
                    self.assertIs(container["securityContext"].get("readOnlyRootFilesystem"), True, label)
                    self.assertFalse(container["image"].endswith(":latest"), label)
                    self.assertIs(container["securityContext"].get("runAsNonRoot"), True, label)
                    self.assertIs(container["securityContext"].get("allowPrivilegeEscalation"), False, label)
                    self.assertEqual(container["securityContext"].get("capabilities", {}).get("drop"), ["ALL"], label)
        ext_docs = [
            d for d in yaml.safe_load_all(
                (ROOT / "ops/deploy/apps/overlays/kind-mesh/ext-authz.yaml").read_text(encoding="utf-8")
            )
            if d and d.get("kind") == "Deployment"
        ]
        ext_env = {e["name"]: e.get("value") for e in ext_docs[0]["spec"]["template"]["spec"]["containers"][0]["env"]}
        self.assertTrue(ext_env.get("EXT_AUTHZ_PLATFORM_ISSUER"), "EXT_AUTHZ_PLATFORM_ISSUER must be configured")

        kustomization = yaml.safe_load(
            (ROOT / "ops/deploy/apps/overlays/kind-mesh/kustomization.yaml").read_text(encoding="utf-8")
        )
        cm_files = [f for gen in kustomization.get("configMapGenerator", []) for f in gen.get("files", [])]
        self.assertFalse(any(".pem" in f for f in cm_files), "private keys must not be in ConfigMaps")
        sec_files = [f for gen in kustomization.get("secretGenerator", []) for f in gen.get("files", [])]
        self.assertTrue(any("test-platform.pem" in f for f in sec_files))

        nps = [
            d for d in yaml.safe_load_all(
                (ROOT / "ops/deploy/apps/overlays/kind-mesh/networkpolicy.yaml").read_text(encoding="utf-8")
            )
            if d and d.get("kind") == "NetworkPolicy"
        ]
        self.assertNotIn("allow-mesh-e2e-apk", {np["metadata"]["name"] for np in nps})
        gw_np = next(np for np in nps if np["metadata"]["name"] == "allow-mesh-gateway")
        self.assertEqual(
            gw_np["spec"]["podSelector"],
            {"matchLabels": {"app.kubernetes.io/name": "envoy-mesh"}},
        )
        platform_rule = next(
            r for r in gw_np["spec"]["egress"]
            if any(
                t.get("namespaceSelector", {}).get("matchLabels", {}).get("kubernetes.io/metadata.name")
                == "aiforall-platform"
                for t in r.get("to", [])
            )
        )
        self.assertEqual({p["port"] for p in platform_rule["ports"]}, {8443})
        ext_np = next(np for np in nps if np["metadata"]["name"] == "allow-mesh-ext-authz")
        self.assertEqual(
            ext_np["spec"]["podSelector"],
            {"matchLabels": {"app.kubernetes.io/name": "ext-authz"}},
        )
        pg_rules = [
            r for r in ext_np["spec"]["egress"]
            if any(p["port"] == 5432 for p in r.get("ports", []))
        ]
        self.assertEqual(len(pg_rules), 1)
        self.assertEqual(
            pg_rules[0]["to"][0]["podSelector"],
            {"matchLabels": {"app.kubernetes.io/name": "postgres"}},
        )

if __name__ == "__main__":
    unittest.main()
