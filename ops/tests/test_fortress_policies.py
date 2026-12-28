"""Offline contract tests for Fortress Wave 1 policies (STORY-040.04, 040.05, 040.06)."""

from __future__ import annotations

from pathlib import Path
import tomllib
import unittest
import yaml


ROOT = Path(__file__).resolve().parents[2]


def _load_yaml_docs(rel_path: str) -> list[dict]:
    raw = (ROOT / rel_path).read_text(encoding="utf-8")
    return [doc for doc in yaml.safe_load_all(raw) if doc is not None]


class FortressPolicyContractTests(unittest.TestCase):
    def test_supply_chain_cargo_deny_and_vet_configs_are_valid_and_strict(self):
        deny = tomllib.loads((ROOT / "deny.toml").read_text(encoding="utf-8"))
        self.assertEqual(deny["advisories"]["yanked"], "deny")
        self.assertEqual(deny["bans"]["wildcards"], "deny")
        self.assertEqual(deny["sources"]["unknown-registry"], "deny")
        self.assertEqual(deny["sources"]["unknown-git"], "deny")
        self.assertIn("https://github.com/Djoe-Denne/rustycog", deny["sources"]["allow-git"])

        vet = tomllib.loads((ROOT / "supply-chain/config.toml").read_text(encoding="utf-8"))
        for crate in ("tenant-vault", "browser-session-proof", "password-kdf", "transit-transport"):
            self.assertIn("crypto-safe", vet["policy"][crate]["criteria"])

    def test_kyverno_cosign_and_distroless_admission_policies_enforce_hardening(self):
        docs = _load_yaml_docs("ops/deploy/production-images/kyverno-cosign-admission.yaml")
        self.assertEqual(len(docs), 2)
        cosign_pol, pod_pol = docs
        self.assertEqual(cosign_pol["spec"]["validationFailureAction"], "Enforce")
        self.assertEqual(cosign_pol["spec"]["failurePolicy"], "Fail")
        verify_img = cosign_pol["spec"]["rules"][0]["verifyImages"][0]
        self.assertIn("ghcr.io/djoe-denne/*", verify_img["imageReferences"])
        self.assertTrue(verify_img["verifyDigest"])
        self.assertEqual(
            verify_img["attestors"][0]["entries"][0]["keyless"]["issuer"],
            "https://token.actions.githubusercontent.com",
        )
        self.assertEqual(verify_img["attestations"][0]["predicateType"], "https://spdx.dev/Document")

        rules_by_name = {r["name"]: r for r in pod_pol["spec"]["rules"]}
        pattern = rules_by_name["require-readonly-nonroot-drop-all"]["validate"]["pattern"]["spec"]
        for container_group in ("containers", "=(initContainers)", "=(ephemeralContainers)"):
            self.assertIn(container_group, pattern)
            c_sec = pattern[container_group][0]["securityContext"]
            self.assertIs(c_sec["readOnlyRootFilesystem"], True)
            self.assertIs(c_sec["runAsNonRoot"], True)
            self.assertIs(c_sec["allowPrivilegeEscalation"], False)
            self.assertEqual(c_sec["capabilities"]["drop"], ["ALL"])
        sa_rule = rules_by_name["disable-serviceaccount-automount"]
        self.assertIs(sa_rule["validate"]["pattern"]["spec"]["automountServiceAccountToken"], False)
        img_pattern = rules_by_name["deny-unapproved-image-registries"]["validate"]["pattern"]["spec"]
        for container_group in ("containers", "=(initContainers)", "=(ephemeralContainers)"):
            self.assertIn(container_group, img_pattern)
            self.assertIn("@sha256:*", img_pattern[container_group][0]["image"])

    def test_redis_acls_isolate_prefixes_and_block_dangerous_commands(self):
        acl = (ROOT / "ops/deploy/security/redis-acls.conf").read_text(encoding="utf-8")
        self.assertIn("user default off -@all", acl)
        for svc in ("svc_iam", "svc_ext_authz", "svc_hive", "svc_manifesto", "svc_sentinel_sync", "svc_lazaret"):
            lines = [line for line in acl.splitlines() if line.startswith(f"user {svc} ")]
            self.assertEqual(len(lines), 1, f"missing Redis ACL user {svc}")
            for forbidden in ("-flushall", "-flushdb", "-config", "-keys", "-@dangerous"):
                self.assertIn(forbidden, lines[0])

    def test_openbao_kms_autounseal_requires_tls13_mtls_and_kms_seal(self):
        hcl = (ROOT / "ops/deploy/openbao/kms-autounseal-worm.hcl").read_text(encoding="utf-8")
        self.assertIn('tls_min_version          = "tls13"', hcl)
        self.assertIn("tls_require_and_verify_client_cert = true", hcl)
        self.assertIn('seal "awskms"', hcl)
        self.assertIn("ui = false", hcl)

    def test_p4_knative_runtimeclass_and_network_policy_enforce_sandbox_isolation(self):
        rcs = _load_yaml_docs("ops/deploy/p4/knative/runtimeclass.yaml")
        handlers = {doc["metadata"]["name"]: doc["handler"] for doc in rcs}
        self.assertEqual(handlers.get("apparatus-kata"), "kata")
        self.assertEqual(handlers.get("apparatus-gvisor"), "runsc")

        nps = _load_yaml_docs("ops/deploy/p4/knative/network-policy.yaml")
        self.assertEqual(len(nps), 1)
        spec = nps[0]["spec"]
        self.assertEqual(spec["ingress"], [])
        self.assertEqual(len(spec["egress"]), 1)
        self.assertEqual(spec["egress"][0]["ports"], [{"protocol": "TCP", "port": 8080}])
        self.assertEqual(
            spec["egress"][0]["to"][0]["namespaceSelector"]["matchLabels"]["kubernetes.io/metadata.name"],
            "aiforall-gateway",
        )

    def test_security_policies_align_with_canonical_namespaces(self):
        canonical = {
            doc["metadata"]["name"]
            for doc in _load_yaml_docs("ops/deploy/apps/base/namespaces.yaml")
            if doc.get("kind") == "Namespace"
        }
        canonical.add("apparatus-plugins")
        kyverno_docs = _load_yaml_docs("ops/deploy/production-images/kyverno-cosign-admission.yaml")
        self.assertEqual(len(kyverno_docs), 2)
        cosign_pol, pod_pol = kyverno_docs
        for pol in kyverno_docs:
            for rule in pol["spec"]["rules"]:
                for entry in rule["match"]["any"]:
                    ns_list = set(entry["resources"]["namespaces"])
                    self.assertTrue(ns_list <= canonical, f"unknown namespaces in Kyverno: {ns_list - canonical}")
        rule_names = {rule["name"] for rule in pod_pol["spec"]["rules"]}
        self.assertIn("deny-unapproved-image-registries", rule_names)

        audit_pol = _load_yaml_docs("ops/deploy/security/ids/k8s-audit-policy.yaml")[0]
        secret_rule = next(
            r for r in audit_pol["rules"]
            if any("secrets" in res.get("resources", []) for res in r.get("resources", []))
        )
        self.assertTrue(set(secret_rule["namespaces"]) <= canonical)

        honey = _load_yaml_docs("ops/deploy/security/ids/honey-tokens.yaml")
        for doc in honey:
            if doc["kind"] == "Secret":
                self.assertIn(doc["metadata"]["namespace"], canonical)

        tpm_docs = _load_yaml_docs("ops/deploy/security/ids/tpm-controlplane-gate.yaml")
        self.assertIn(tpm_docs[0]["metadata"]["namespace"], canonical)

        tetragon = _load_yaml_docs("ops/deploy/security/ids/tetragon-rust-services.yaml")
        self.assertEqual(tetragon[0]["kind"], "TracingPolicy")
        exprs = {
            expr["key"]: expr["values"]
            for expr in tetragon[0]["spec"]["podSelector"]["matchExpressions"]
        }
        self.assertEqual(exprs.get("app.kubernetes.io/part-of"), ["aiforall"])
        self.assertIn("podSelector", tetragon[1]["spec"])

    def test_four_layer_ids_manifests_cover_worm_tpm_tetragon_and_honey_tokens(self):
        # Layer A: WORM audit policy & < 5s P0 alerts
        audit_pol = _load_yaml_docs("ops/deploy/security/ids/k8s-audit-policy.yaml")[0]
        watched = {r for rule in audit_pol["rules"] for res in rule.get("resources", []) for r in res.get("resources", [])}
        for sub in ("pods/exec", "pods/attach", "pods/ephemeralcontainers", "pods/portforward", "secrets"):
            self.assertIn(sub, watched)

        layer_a = _load_yaml_docs("ops/deploy/security/ids/worm-audit-alerts.yaml")[0]
        group_a = layer_a["spec"]["groups"][0]
        self.assertEqual(group_a["interval"], "5s")
        alert_names_a = {r["alert"] for r in group_a["rules"]}
        self.assertTrue(
            {"ZeroHumanTouchPodAccessDetected", "UnauthorizedApplicationSecretAccess", "OutOfBandNonFluxClusterMutation"}
            <= alert_names_a
        )

        # Layer B: TPM device binding + UnattestedExternalSource P0 alert
        layer_b = _load_yaml_docs("ops/deploy/security/ids/tpm-controlplane-gate.yaml")
        self.assertEqual(len(layer_b), 2)
        gate_cfg = yaml.safe_load(layer_b[0]["data"]["policy.yaml"])
        self.assertTrue(gate_cfg["transport"]["require_client_certificate"])
        self.assertEqual(gate_cfg["on_unattested_or_external_replay"]["emit_alert"], "UnattestedExternalSource")
        alert_names_b = {r["alert"] for r in layer_b[1]["spec"]["groups"][0]["rules"]}
        self.assertIn("UnattestedExternalSource", alert_names_b)

        # Layer C: Cilium Tetragon Sigkill policies (3 split least-privilege policies)
        tetragon = _load_yaml_docs("ops/deploy/security/ids/tetragon-rust-services.yaml")
        self.assertEqual(len(tetragon), 3)
        by_name = {doc["metadata"]["name"]: doc for doc in tetragon}
        no_exec = by_name["oodhive-rust-services-no-exec-or-memfd"]
        op_exec = by_name["oodhive-operator-restricted-exec"]
        egress = by_name["oodhive-rust-services-egress-socket-allowlist"]

        syscalls = {kp["call"] for kp in no_exec["spec"]["kprobes"]}
        self.assertTrue({"sys_execve", "sys_execveat", "sys_memfd_create", "security_file_open"} <= syscalls)
        for kp in no_exec["spec"]["kprobes"]:
            actions = [a["action"] for sel in kp["selectors"] for a in sel["matchActions"]]
            self.assertIn("Sigkill", actions)
        execve_kp = next(kp for kp in no_exec["spec"]["kprobes"] if kp["call"] == "sys_execve")
        self.assertEqual(
            execve_kp["selectors"][0]["matchNamespaces"][0],
            {"namespace": "Mnt", "operator": "NotIn", "values": ["host_ns"]},
        )
        file_open = next(kp for kp in no_exec["spec"]["kprobes"] if kp["call"] == "security_file_open")
        blocked_prefixes = set(file_open["selectors"][0]["matchArgs"][0]["values"])
        self.assertTrue(
            {"/run/secrets/kubernetes.io/serviceaccount/", "/proc/self/environ"} <= blocked_prefixes
        )
        no_exec_components = next(
            e["values"] for e in no_exec["spec"]["podSelector"]["matchExpressions"]
            if e["key"] == "app.kubernetes.io/component"
        )
        self.assertNotIn("operator", no_exec_components)
        op_components = next(
            e["values"] for e in op_exec["spec"]["podSelector"]["matchExpressions"]
            if e["key"] == "app.kubernetes.io/component"
        )
        self.assertEqual(op_components, ["operator"])
        op_allowed = set(op_exec["spec"]["kprobes"][0]["selectors"][0]["matchArgs"][0]["values"])
        self.assertIn("/usr/local/bin/cosign", op_allowed)
        egress_calls = {kp["call"] for kp in egress["spec"]["kprobes"]}
        self.assertTrue({"tcp_connect", "udp_sendmsg"} <= egress_calls)

        # Base gateway NetworkPolicy scopes plugin ingress strictly to lazaret pods.
        base_nps = _load_yaml_docs("ops/deploy/apps/base/networkpolicies.yaml")
        gw_deny = next(
            d for d in base_nps
            if d["metadata"]["namespace"] == "aiforall-gateway" and d["metadata"]["name"] == "default-deny"
        )
        self.assertNotIn("ingress", gw_deny["spec"])
        gw_lazaret = next(
            d for d in base_nps
            if d["metadata"]["namespace"] == "aiforall-gateway" and d["metadata"]["name"] == "allow-plugins-to-lazaret"
        )
        self.assertEqual(gw_lazaret["spec"]["podSelector"], {"matchLabels": {"app.kubernetes.io/name": "lazaret"}})

        # Layer D: Honey-Tokens K8s Secrets + PrometheusRule + PostgreSQL trigger
        honey = _load_yaml_docs("ops/deploy/security/ids/honey-tokens.yaml")
        secret_names = {doc["metadata"]["name"] for doc in honey if doc["kind"] == "Secret"}
        self.assertEqual(secret_names, {"prod-pg-master-recovery-key", "openbao-root-emergency-shard"})
        sql = (ROOT / "ops/deploy/security/ids/postgres-canary.sql").read_text(encoding="utf-8")
        self.assertIn("00000000-0000-4000-8000-00000000ca4a", sql)
        self.assertIn("OODHIVE_HONEY_TOKEN_TRIGGERED", sql)
        self.assertIn("oodhive_canary_auditor", sql)

    def test_kind_apparatus_and_monolith_manifests_enforce_pss_restricted_and_pinned_egress(self):
        for rel in ("ops/deploy/apps/base/namespaces.yaml", "ops/deploy/p4/namespace.yaml"):
            for doc in _load_yaml_docs(rel):
                if doc.get("kind") == "Namespace":
                    self.assertEqual(
                        doc["metadata"]["labels"].get("pod-security.kubernetes.io/enforce"),
                        "restricted",
                        f"{rel}:{doc['metadata']['name']} must enforce restricted PSS",
                    )

        for rel in ("ops/deploy/p4/operator.yaml", "ops/deploy/p4/admit-job.yaml"):
            docs = _load_yaml_docs(rel)
            workloads = [d for d in docs if d.get("kind") in ("Deployment", "Job")]
            self.assertEqual(len(workloads), 1, rel)
            pod = workloads[0]["spec"]["template"]["spec"]
            self.assertFalse(pod.get("initContainers"), f"{rel} must not use root initContainers")
            self.assertFalse(any("hostPath" in v for v in pod.get("volumes", [])), f"{rel} must not mount hostPath")
            for container in pod["containers"]:
                self.assertIs(container["securityContext"].get("readOnlyRootFilesystem"), True, rel)
                for env in container.get("env", []):
                    if env["name"] in ("APPARATUS_VAULT_ADDR", "APPARATUS_VAULT_ADDR_NETWORK", "APPARATUS_PLUGIN_ENROLL_URL"):
                        self.assertTrue(env["value"].startswith("https://"), f"{rel}:{env['name']}")

        compose_np = _load_yaml_docs(
            "ops/deploy/apps/overlays/kind-demo-monolith/allow-oodhive-compose-egress-np.yaml"
        )[0]
        cidrs = [
            t["ipBlock"]["cidr"]
            for rule in compose_np["spec"]["egress"]
            for t in rule.get("to", [])
            if "ipBlock" in t
        ]
        self.assertEqual(cidrs, ["192.168.65.254/32"])

        import re
        enroll_raw = (ROOT / "ops/deploy/apps/overlays/kind-demo-monolith/enroll-job.yaml").read_text(encoding="utf-8")
        self.assertIsNone(re.search(r"(?:^|\s)-k(?:\s|$)|--insecure", enroll_raw))
        self.assertNotIn("http://oodhive-monolith", enroll_raw)
        enroll_doc = _load_yaml_docs("ops/deploy/apps/overlays/kind-demo-monolith/enroll-job.yaml")[0]
        enroll_c = enroll_doc["spec"]["template"]["spec"]["containers"][0]
        self.assertIs(enroll_c["securityContext"].get("readOnlyRootFilesystem"), True)

    def test_waves_1_2_3_hardening_and_zero_orphan_security_artifacts(self):
        import json

        # 1. OpenFGA authentication and patched Redis/OpenFGA/Envoy/Postgres/Zot image pins
        values = yaml.safe_load((ROOT / "ops/deploy/charts/kind-minimal/values.yaml").read_text(encoding="utf-8"))
        self.assertTrue(values["redis"]["image"].startswith("redis:7.2.17-bookworm@sha256:"))
        self.assertTrue(values["openfga"]["image"].startswith("openfga/openfga:v1.23.1@sha256:"))
        self.assertTrue(values["openfga"]["cliImage"].startswith("openfga/cli:v0.9.0@sha256:"))
        self.assertTrue(values["postgres"]["image"].startswith("postgres:15.20-alpine@sha256:"))
        self.assertTrue(values["zot"]["image"].startswith("ghcr.io/project-zot/zot:v2.1.24@sha256:"))
        self.assertEqual(values["openfga"]["authSecret"], "openfga-authn")

        openfga_tpl = (ROOT / "ops/deploy/charts/kind-minimal/templates/openfga.yaml").read_text(encoding="utf-8")
        self.assertIn("OPENFGA_AUTHN_METHOD", openfga_tpl)
        self.assertIn("OPENFGA_AUTHN_PRESHARED_KEYS", openfga_tpl)

        # 2. Role-scoped NetworkPolicies + OpenBao pod label/port 8443 alignment (F-2, F-15)
        openbao_tpl = (ROOT / "ops/deploy/charts/kind-minimal/templates/openbao.yaml").read_text(encoding="utf-8")
        self.assertIn('aiforall.dev/kind-minimal: "true"', openbao_tpl)
        net_tpl = (ROOT / "ops/deploy/charts/kind-minimal/templates/network.yaml").read_text(encoding="utf-8")
        self.assertNotIn("kind-local-native-ingress", net_tpl)
        self.assertNotIn("port: 8200", net_tpl.split("kind-local-openbao-ingress")[1].split("kind-local-platform-services-ingress")[0])
        for policy_name in (
            "kind-local-openfga-ingress",
            "kind-local-postgres-ingress",
            "kind-local-redis-ingress",
            "kind-local-openbao-ingress",
            "kind-local-apparatus-ingress",
        ):
            self.assertIn(policy_name, net_tpl)

        # 3. OpenBao bootstrap roles bind explicit audience and disable default policy
        bootstrap = json.loads((ROOT / "ops/deploy/openbao/bootstrap.json").read_text(encoding="utf-8"))
        for role_name, role in bootstrap["roles"].items():
            self.assertTrue(role.get("audience"), f"OpenBao role {role_name} missing audience")
            self.assertIs(
                role.get("token_no_default_policy"),
                True,
                f"OpenBao role {role_name} must set token_no_default_policy=true",
            )

        # 4. Kyverno enforces plugin sandbox RuntimeClass and points to real Cosign signing+attesting workflow (F-7)
        kyverno_docs = _load_yaml_docs("ops/deploy/production-images/kyverno-cosign-admission.yaml")
        pod_rule_names = {r["name"] for r in kyverno_docs[1]["spec"]["rules"]}
        self.assertIn("require-plugin-sandbox-runtimeclass", pod_rule_names)
        keyless = kyverno_docs[0]["spec"]["rules"][0]["verifyImages"][0]["attestors"][0]["entries"][0]["keyless"]
        subject = keyless["subjectRegExp"]
        self.assertRegex(
            "https://github.com/Djoe-Denne/IAMRusty/.github/workflows/release-images.yml@refs/heads/master",
            subject,
        )
        self.assertRegex(
            "https://github.com/Djoe-Denne/IAMRusty/.github/workflows/release-images.yml@refs/tags/v1.2.3",
            subject,
        )
        self.assertNotRegex(
            "https://github.com/Djoe-Denne/IAMRusty/.github/workflows/release-images.yml@refs/heads/evil",
            subject,
        )
        workflow_name = subject.replace("\\.", ".").split(".github/workflows/")[1].split("@")[0]
        wf_path = ROOT / ".github/workflows" / workflow_name
        self.assertTrue(wf_path.is_file())
        wf_text = wf_path.read_text(encoding="utf-8")
        for token in ("id-token: write", "cosign sign", "cosign attest"):
            self.assertIn(token, wf_text)

        # 5. Security baseline kustomization wires every security artifact and is composed by production-security overlay
        sec_kust = (ROOT / "ops/deploy/security/kustomization.yaml").read_text(encoding="utf-8")
        for expected_ref in (
            "ids/",
            "kyverno-cosign-admission.yaml",
            "postgres-rls-roles.sql",
            "redis-acls.conf",
            "kms-autounseal-worm.hcl",
            "bootstrap.json",
            "k8s-audit-policy.yaml",
        ):
            self.assertIn(expected_ref, sec_kust)
        prod_sec = (ROOT / "ops/deploy/apps/overlays/production-security/kustomization.yaml").read_text(encoding="utf-8")
        self.assertIn("../../../security", prod_sec)

        # 6. Supply-chain workflow enforces cargo-deny, cargo-audit, architecture-check, Trivy, and Verus+Kani
        sc_wf = (ROOT / ".github/workflows/supply-chain.yml").read_text(encoding="utf-8")
        for required_cmd in (
            "Cargo.lock",
            "cargo deny check",
            "cargo audit",
            "ops/architecture-check/Cargo.toml",
            '"trivy", "image"',
            "verus-0.2026.12.20.7c69201-x86-linux.zip",
            "kani-verifier --version",
            "--verify-mutations --require-external-provers",
        ):
            self.assertIn(required_cmd, sc_wf)
        self.assertIn("ignore-scripts=true", (ROOT / "web/.npmrc").read_text(encoding="utf-8"))
        self.assertIn('unsafe_code = "forbid"', (ROOT / "runtime/web/Cargo.toml").read_text(encoding="utf-8"))

        # 7. Redis ACLs cover Lazaret CAS namespace, rate-admission users, and scoped &<channel> rules (F-4)
        acl = (ROOT / "ops/deploy/security/redis-acls.conf").read_text(encoding="utf-8")
        self.assertIn("~lazaret:cas:*", acl)
        self.assertIn("user admission-iam ", acl)
        for line in acl.splitlines():
            if not line.startswith("user ") or line.startswith("user default "):
                continue
            self.assertIn("resetchannels", line, f"Redis ACL user missing resetchannels: {line}")
            if "+@pubsub" in line or "+publish" in line:
                self.assertIn("&", line, f"Redis pub/sub user missing channel pattern: {line}")

        # 8. Workspace Cargo.lock bans openssl-sys, native-tls, and legacy reqwest 0.11
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
        locked_names = {(p["name"], p["version"]) for p in lock["package"]}
        self.assertFalse(any(n == "openssl-sys" for n, _ in locked_names), "Cargo.lock contains banned openssl-sys")
        self.assertFalse(any(n == "native-tls" for n, _ in locked_names), "Cargo.lock contains banned native-tls")
        self.assertFalse(
            any(n == "reqwest" and v.startswith("0.11.") for n, v in locked_names),
            "Cargo.lock contains legacy reqwest 0.11",
        )

    def test_envoy_configs_block_all_service_internal_and_honey_prefixes(self):
        envoy_sources = [
            ("ops/deploy/mesh/envoy.yaml", False),
            ("ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml", True),
            ("ops/tests/k6/ci/config/envoy.yaml", False),
        ]
        for rel, is_configmap in envoy_sources:
            if is_configmap:
                docs = _load_yaml_docs(rel)
                cm = next(d for d in docs if d.get("kind") == "ConfigMap" and "envoy.yaml" in d.get("data", {}))
                cfg = yaml.safe_load(cm["data"]["envoy.yaml"])
            else:
                cfg = yaml.safe_load((ROOT / rel).read_text(encoding="utf-8"))
            routes = [
                route
                for listener in cfg["static_resources"]["listeners"]
                for chain in listener["filter_chains"]
                for flt in chain["filters"]
                if "route_config" in flt.get("typed_config", {})
                for vhost in flt["typed_config"]["route_config"]["virtual_hosts"]
                for route in vhost["routes"]
            ]
            for svc in ("iam", "hive", "manifesto", "telegraph"):
                catchall_idx = next(
                    (
                        i
                        for i, r in enumerate(routes)
                        if r.get("match", {}).get("prefix") == f"/{svc}/"
                    ),
                    len(routes),
                )
                for suffix in ("internal", "_internal"):
                    prefix = f"/{svc}/{suffix}/"
                    block_idx = next(
                        (
                            i
                            for i, r in enumerate(routes)
                            if r.get("match", {}).get("prefix") == prefix
                            and r.get("direct_response", {}).get("status") == 404
                        ),
                        None,
                    )
                    self.assertIsNotNone(
                        block_idx, f"{rel} missing 404 direct_response for {prefix}"
                    )
                    self.assertLess(
                        block_idx,
                        catchall_idx,
                        f"{rel} blocks {prefix} after /{svc}/ catch-all",
                    )


if __name__ == "__main__":
    unittest.main()
