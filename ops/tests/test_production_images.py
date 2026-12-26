"""STORY-040.04 E1: offline build and admission contracts, without a daemon."""

import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
IMAGES = ROOT / "ops/deploy/production-images"
INVENTORY = json.loads((ROOT / "ops/deploy/build/targets.json").read_text(
    encoding="utf-8"))["variable"]["inventory"]["default"]
MIGRATIONS = {"iam", "hive", "telegraph", "manifesto", "lazaret"}
# P4 needs its own post-boot Cosign process (ADR 0008). It cannot join this set.
APPS = (set(INVENTORY["groups"]["workspace"]) - {"controller"}) | {"monolith", "web"}
JOBS = {name + "-migration" for name in MIGRATIONS}
TARGETS = APPS | JOBS
MESH = {"iam", "hive", "telegraph", "manifesto"}
BASE = ("gcr.io/distroless/cc-debian13:nonroot@sha256:"
        "c1d567fe26771fdc8e105374fd74518b8c0b0835854e50002155f8bf0c5b3136")


def uid(name):
    return 65534 if name in {"ext-authz", "monolith"} else 1000


def stages():
    """Read the deliberately small, single-line packaging stage grammar."""
    result = {}
    for line in (IMAGES / "Dockerfile").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("FROM "):
            _, base, keyword, stage = line.split()
            if keyword != "AS" or stage in result:
                raise AssertionError(line)
            result[stage] = (base, [])
        else:
            result[stage][1].append(line)
    return result


class ProductionBuildTests(unittest.TestCase):
    def test_isolated_bake_graph_preserves_release_and_has_no_destination(self):
        recipe = IMAGES / "bake.json"
        self.assertTrue(recipe.is_file(), "missing isolated production Bake graph")
        graph = json.loads(recipe.read_text(encoding="utf-8"))
        self.assertEqual(set(graph), {"group", "target"})
        self.assertEqual(set(graph["group"]), {"production-apps", "production-migrations"})
        for group, names in (("production-apps", APPS), ("production-migrations", JOBS)):
            self.assertCountEqual(graph["group"][group]["targets"],
                                  ["production-" + n for n in names])
        targets = graph["target"]
        self.assertEqual(set(targets), {"production-" + n for n in TARGETS}
                         | {"production-artifacts", "_rust"})
        producer = targets["production-artifacts"]
        self.assertEqual(producer["dockerfile"], "Dockerfile.build")
        self.assertEqual(producer["target"], "artifacts")
        self.assertEqual(producer["args"]["CARGO_PROFILE"], "release")
        self.assertEqual(producer["args"]["DELIVERY_PROFILE"], "workspace")
        self.assertRegex(producer["args"]["BUILDKIT_SYNTAX"], r"^docker/dockerfile:1@sha256:[0-9a-f]{64}$")
        self.assertEqual(set(producer["args"]), {"CARGO_PROFILE", "DELIVERY_PROFILE", "BUILDKIT_SYNTAX"})
        rust = (ROOT / producer["dockerfile"]).read_text(encoding="utf-8")
        self.assertIn('ARG CARGO_BUILD_ARGS="--workspace --bins --features apparatus-operator/controller"', rust)
        self.assertIn("COPY --from=builder /opt/release /app/target/release", rust)
        self.assertEqual(set(producer["contexts"]), {"rust:1.94-slim-bookworm", "debian:bookworm-slim"})
        for base, ref in producer["contexts"].items():
            self.assertIn("FROM " + base + " AS ", rust)
            self.assertRegex(ref, rf"^docker-image://{re.escape(base)}@sha256:[0-9a-f]{{64}}$")
        syntax = (IMAGES / "Dockerfile").read_text(encoding="utf-8").splitlines()[0]
        self.assertEqual(syntax, "# syntax=" + producer["args"]["BUILDKIT_SYNTAX"])
        self.assertEqual("docker-image://" + stages()["server"][0], producer["contexts"]["rust:1.94-slim-bookworm"])
        self.assertEqual(targets["_rust"]["contexts"], {"build-artifacts": "target:production-artifacts"})
        for name, raw in targets.items():
            with self.subTest(name=name):
                inherited = raw.get("inherits", [])
                if name in {"production-web", "production-artifacts", "_rust"}:
                    self.assertFalse(inherited)
                else:
                    self.assertEqual(inherited, ["_rust"])
                resolved = {**(targets["_rust"] if inherited else {}), **raw}
                self.assertEqual(resolved["platforms"], ["linux/amd64"])
                self.assertEqual(resolved["output"], ["type=cacheonly"])
                self.assertEqual(resolved["context"], ".")
                self.assertFalse(set(resolved) - {
                    "dockerfile", "target", "inherits", "platforms", "args", "output", "context", "contexts"})
                if name == "production-artifacts":
                    continue
                self.assertNotIn("args", resolved)
                self.assertEqual(resolved["dockerfile"], "ops/deploy/production-images/Dockerfile")
                self.assertEqual(resolved.get("contexts", {}), {} if name == "production-web"
                                 else {"build-artifacts": "target:production-artifacts"})
                if name != "_rust":
                    self.assertEqual(resolved["target"], name.removeprefix("production-"))

    def test_runtime_stages_use_only_one_executable_and_the_expected_assets(self):
        self.assertTrue((IMAGES / "Dockerfile").is_file(), "missing shell-free image stages")
        parsed = stages()
        self.assertEqual(set(parsed), TARGETS | {"runtime", "frontend", "server", "build-artifacts"})
        self.assertEqual(parsed["build-artifacts"], ("scratch", []))
        self.assertEqual(parsed["runtime"], (BASE, ["WORKDIR /app"]))
        for name in TARGETS:
            with self.subTest(name=name):
                parent, lines = parsed[name]
                self.assertEqual(parent, "runtime")
                self.assertEqual(lines[-2], f"USER {uid(name)}:{uid(name)}")
                source = "build-artifacts"
                if name == "web":
                    source = "server"
                    binary = "aiforall-web"
                elif name == "monolith":
                    binary = INVENTORY["extra_outputs"]["workspace"]["oodhive-monolith"]
                else:
                    outputs = INVENTORY["targets"][name.removesuffix("-migration")]["outputs"]
                    binary, = [v for k, v in outputs.items() if k.endswith("-migration") == (name in JOBS)]
                path = {"monolith": "/usr/local/bin/oodhive-monolith",
                        "sentinel": "/app/worker"}.get(name, "/app/" + binary)
                if name in JOBS:
                    path = "/app/migration"
                args = [path, "up"] if name in JOBS else [path]
                self.assertTrue(lines[-1].startswith("ENTRYPOINT "))
                self.assertEqual(json.loads(lines[-1].removeprefix("ENTRYPOINT ")), args)
                directory = "/build" if name == "web" else "/app"
                copies = [f"COPY --link --from={source} --chmod=0555 {directory}/target/release/{binary} {path}"]
                if name in {"telegraph", "monolith"}:
                    copies.append("COPY --link --chmod=u=rX,go=rX services/Telegraph/resources/ /app/resources/")
                if name == "web":
                    copies.append("COPY --link --from=frontend --chmod=u=rX,go=rX /build/dist/ /app/dist/")
                env = {
                    "web": ["ENV AIFORALL_WEB_DIST=/app/dist AIFORALL_WEB_BIND=0.0.0.0:8085"],
                    "work-connect": ["ENV WORK_CONNECT_CONFIG=/app/config/work-connect.toml"],
                    "ext-authz": ["ENV PORT=8090"],
                }.get(name, [])
                port = {"lazaret": 8080, "ext-authz": 8090, "web": 8085}.get(name, 8443)
                expose = [] if name in JOBS or name == "sentinel" else [f"EXPOSE {port}"]
                self.assertEqual(lines[:-2], copies + env + expose)

    def test_web_producers_match_existing_build_and_context_includes_tooling(self):
        self.assertTrue((IMAGES / "Dockerfile.dockerignore").is_file(), "missing closed packaging context")
        parsed = stages()
        original = (ROOT / INVENTORY["web"]["dockerfile"]).read_text(encoding="utf-8")
        for name in ("frontend", "server"):
            base, steps = parsed[name]
            self.assertRegex(base, r"@sha256:[0-9a-f]{64}$")
            stage = original.split(f" AS {name}\n")[1].split("\nFROM ")[0]
            self.assertEqual(steps, stage.strip().splitlines())
        self.assertIn("FROM " + parsed["frontend"][0] + " AS frontend", original)
        ignore = (IMAGES / "Dockerfile.dockerignore").read_text(encoding="utf-8").splitlines()
        self.assertEqual(ignore[0], "**")
        self.assertEqual({line for line in ignore if line.startswith("!")}, {
            "!web/tooling/import-boundaries.ts", "!web/index.html", "!web/package.json",
            "!web/package-lock.json", "!web/vite.config.ts", "!web/tsconfig.json",
            "!web/src/**/*.ts", "!web/src/**/*.tsx", "!runtime/web/src/main.rs",
            "!runtime/web/Cargo.toml", "!runtime/web/Cargo.lock",
            "!services/Telegraph/resources/templates/*.html", "!services/Telegraph/resources/templates/*.txt",
            "!services/Telegraph/resources/communication_descriptor/*.toml",
        })
        for directory in ("services/Telegraph/resources", "web/src", "runtime/web/src"):
            included = {p for line in ignore if line.startswith(f"!{directory}/") for p in ROOT.glob(line[1:])}
            actual = {p for p in (ROOT / directory).rglob("*") if p.is_file()}
            self.assertTrue(actual)
            self.assertEqual(included, actual, "review new source types before packaging")


class AdmissionFixtureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = IMAGES / "admission.py"
        if path.is_file():
            spec = importlib.util.spec_from_file_location("production_admission", path)
            cls.policy = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(cls.policy)

    def setUp(self):
        self.assertTrue(hasattr(self, "policy"), "missing offline admission policy")

    def sample(self, name):
        # Reserved DNS and synthetic bytes only. No signing material or registry.
        subject = f"fixture.invalid/{name}@sha256:" + hashlib.sha256(name.encode()).hexdigest()
        authority = {"repository": f"fixture.invalid/{name}", "issuer": "https://issuer.invalid",
                     "identity": "https://build.invalid/workflow"}
        evidence = {"subject": subject, "issuer": authority["issuer"], "identity": authority["identity"],
                    "signatureVerified": True, "chainVerified": True, "inclusionVerified": True,
                    "provenanceSubject": subject, "sbomSubject": subject,
                    "provenanceVerified": True, "sbomVerified": True}
        return self.policy.render(name, subject), evidence, authority

    def test_all_roles_are_bound_to_their_own_identity_and_read_only_pod(self):
        self.assertEqual(set(self.policy.TARGETS), TARGETS)
        for name in TARGETS:
            with self.subTest(name=name):
                unbound = self.policy.render(name)
                self.assertIsNone(unbound["podSpec"]["containers"][0]["image"])
                self.assertFalse({"apiVersion", "kind", "metadata"} & set(unbound))
                request, evidence, authority = self.sample(name)
                self.assertFalse(self.policy.matches_fixture(name, request, evidence))
                self.assertTrue(self.policy.matches_fixture(name, request, evidence, authority))
                self.assertEqual(request["role"], "Job" if name in JOBS else "Deployment")
                pod = request["podSpec"]
                self.assertIs(pod["automountServiceAccountToken"], False)
                self.assertEqual(pod["securityContext"]["fsGroup"], uid(name))
                self.assertEqual(pod["restartPolicy"], "Never" if name in JOBS else "Always")
                container, = pod["containers"]
                for spec in (pod, container):
                    security = spec["securityContext"]
                    self.assertIs(security["runAsNonRoot"], True)
                    self.assertEqual((security["runAsUser"], security["runAsGroup"]), (uid(name), uid(name)))
                    self.assertEqual(security["seccompProfile"], {"type": "RuntimeDefault"})
                self.assertIs(container["securityContext"]["readOnlyRootFilesystem"], True)
                self.assertIs(container["securityContext"]["allowPrivilegeEscalation"], False)
                self.assertIs(container["securityContext"]["privileged"], False)
                self.assertEqual(container["securityContext"]["capabilities"], {"drop": ["ALL"]})
                self.assertTrue(all(v["readOnly"] is True for v in container.get("volumeMounts", [])))
                self.assertFalse(set(container) & {"command", "args", "lifecycle"})
                self.assertNotIn('"exec"', json.dumps(request))
                self.assertNotIn("initContainers", pod)
                self.assertNotIn("ephemeralContainers", pod)
                pod["containers"].append(copy.deepcopy(container))
                self.assertFalse(self.policy.matches_fixture(name, request, evidence, authority))

    def test_lazaret_boot_and_readiness_use_the_provisioned_anchor(self):
        request, _, _ = self.sample("lazaret")
        app, = request["podSpec"]["containers"]
        env = {item["name"]: item["value"] for item in app["env"]}
        self.assertEqual(env["LAZARET_SERVER__TLS_ENABLED"], "true")
        self.assertEqual(env["LAZARET_SERVER__PORT"], "8080")
        self.assertEqual(env["LAZARET_SERVER__TLS_PORT"], "8080")
        self.assertEqual(env["LAZARET_SERVER__TLS_CLIENT_CA_PATH"], "/app/identity-ca/ca.crt")
        self.assertEqual(env["LAZARET_IDENTITY__CA_CERT_PEM_PATH"], env["LAZARET_SERVER__TLS_CLIENT_CA_PATH"])
        self.assertEqual(env["LAZARET_IDENTITY__CA_KEY_PEM_PATH"], "/app/identity-ca/ca.key")
        self.assertEqual(env["LAZARET_SERVER__TLS_CERT_PATH"], "/app/certs/server.crt")
        self.assertEqual(env["LAZARET_SERVER__TLS_KEY_PATH"], "/app/certs/server.key")
        mounts = {entry["mountPath"] for entry in app["volumeMounts"] if entry["readOnly"]}
        self.assertTrue({"/app/identity-ca", "/app/certs"} <= mounts)

    def test_self_consistent_non_fixture_authorities_still_fail(self):
        self.assertIsNone(self.policy.POLICY["releaseAuthority"])
        self.assertEqual(self.policy.POLICY["failurePolicy"], "Fail")
        for field, outside in (("repository", "registry.example/iam"),
                               ("issuer", "https://issuer.example"),
                               ("identity", "https://build.example/workflow")):
            with self.subTest(field=field):
                request, evidence, authority = self.sample("iam")
                authority[field] = outside
                if field == "repository":
                    subject = outside + "@" + evidence["subject"].split("@")[1]
                    request["podSpec"]["containers"][0]["image"] = subject
                    for claim in ("subject", "provenanceSubject", "sbomSubject"):
                        evidence[claim] = subject
                else:
                    evidence[field] = outside
                self.assertFalse(self.policy.matches_fixture("iam", request, evidence, authority))

    def test_health_preserves_verification_outside_tls_containers(self):
        for name in APPS:
            request, _, _ = self.sample(name)
            pod = request["podSpec"]
            app, = pod["containers"]
            env = {item["name"]: item["value"] for item in app["env"]}
            self.assertEqual(env.get("RUN_ENV"), "production")
            if name in {"hive", "monolith"}:
                self.assertEqual(env.get("HIVE_EXTERNAL_LINK_KEY_FILE"), "/run/hive-external-link/key")
            if name == "web":
                self.assertEqual(env["AIFORALL_WEB_TLS_CERT_PATH"], "/app/certs/web.crt")
                self.assertEqual(env["AIFORALL_WEB_TLS_KEY_PATH"], "/app/certs/web.key")
                self.assertEqual(env["AIFORALL_WEB_TLS_CLIENT_CA_PATH"], "/app/certs/ca.crt")
            self.assertNotIn("readinessProbe", app)
            mounts = {m["mountPath"] for m in app["volumeMounts"]}
            self.assertTrue({"/app/trust", "/app/certs", "/run/openbao-ca"} <= mounts)
            self.assertIn({"name": "SSL_CERT_FILE", "value": "/app/trust/ca-bundle.crt"}, app["env"])
            if name == "sentinel":
                self.assertNotIn("readinessGates", pod)
                continue
            check = request["externalReadiness"]
            self.assertEqual(pod["readinessGates"], [{"conditionType": check["conditionType"]}])
            self.assertTrue(check["verifyServerName"] is True and check["verifyChain"] is True)
            service = {"monolith": "oodhive-monolith", "oauth": "oauth-connect"}.get(name, name)
            self.assertEqual(check["serverName"], service + ".{namespace}.svc.{clusterDomain}")
            self.assertEqual(check["connectTo"], "podIP")
            self.assertIs(check["followRedirects"], False)
            self.assertEqual(check["method"], "GET")
            self.assertEqual(check["status"], 405 if name == "ext-authz" else 200)
            self.assertEqual(check["caFile"], "/app/identity-ca/ca.crt" if name == "lazaret"
                             else "/app/certs/ca.crt")
            self.assertEqual(check["scheme"], "HTTPS")
            if name in MESH | {"ext-authz", "web"}:
                self.assertEqual(check["clientCertificate"], "/app/certs/mesh-client.crt")
                self.assertEqual(check["clientKey"], "/app/certs/mesh-client.key")
            paths = {"ext-authz": "/check", "oauth": "/oauth-connect/ready", "monolith": "/ready",
                     "web": "/_web/health"}
            self.assertEqual(check["path"], paths.get(name, f"/{name}/ready"))
            self.assertEqual(check["port"], {"lazaret": 8080, "ext-authz": 8090, "web": 8085}.get(name, 8443))

    def test_mesh_server_requires_client_authentication_and_preserves_gateway_authority(self):
        for name in MESH:
            with self.subTest(name=name):
                req, proof, authority = self.sample(name)
                values = req["podSpec"]["containers"][0]["env"]
                env = {var["name"]: var["value"] for var in values}
                prefix = name.upper()
                self.assertEqual(env.get(prefix + "_SERVER__TLS_ENABLED"), "true")
                self.assertEqual(env.get(prefix + "_SERVER__TLS_REQUIRE_CLIENT_CERT"), "true")
                self.assertEqual(env.get(prefix + "_SERVER__TLS_CLIENT_CA_PATH"), "/app/certs/ca.crt")
                self.assertEqual(env.get(prefix + "_AUTH__MESH__TRUSTED_GATEWAY_SAN"), "envoy-mesh")
                values.append({"name": prefix + "_SERVER__TLS_REQUIRE_CLIENT_CERT", "value": "false"})
                self.assertFalse(self.policy.matches_fixture(name, req, proof, authority))

    def test_denies_missing_unverified_and_misbound_keyless_results(self):
        req, proof, authority = self.sample("iam")
        allowed = self.policy.matches_fixture
        for key in proof:
            with self.subTest(key=key):
                wrong = 1 if proof[key] is True else "other"
                self.assertFalse(allowed("iam", req, {**proof, key: wrong}, authority))
                self.assertFalse(allowed("iam", req, {k: v for k, v in proof.items() if k != key}, authority))
        for invalid in (None, {}, {"verified": True}):
            self.assertFalse(allowed("iam", req, invalid, authority))
        for key in authority:
            for value in (None, "", "*", "https://different.invalid"):
                self.assertFalse(allowed("iam", req, proof, {**authority, key: value}))
        self.assertFalse(allowed("iam", {**req, "verification": proof}, None, authority))
        self.assertFalse(allowed("hive", req, proof, authority))
        self.assertFalse(allowed("controller", req, proof, authority))

    def test_verified_image_is_bound_to_role_digest_and_read_only_inputs(self):
        allowed = self.policy.matches_fixture
        req, proof, authority = self.sample("iam")
        migration, other, other_auth = self.sample("iam-migration")
        self.assertTrue(allowed("iam", req, proof, authority))
        self.assertFalse(allowed("iam", migration, other, other_auth))
        self.assertFalse(allowed("iam-migration", req, proof, authority))
        app = req["podSpec"]["containers"][0]
        app["image"] = "fixture.invalid/iam@" + other["subject"].split("@")[1]
        self.assertFalse(allowed("iam", req, proof, authority))
        app["image"] = proof["subject"]
        app["volumeMounts"][0]["readOnly"] = False
        self.assertFalse(allowed("iam", req, proof, authority))
        for malformed in (None, {}, {"podSpec": {"containers": []}}, {"podSpec": {"containers": [None]}}):
            self.assertFalse(allowed("iam", malformed, proof, authority))

    def test_tag_and_digest_substitution_fail_even_with_matching_claims(self):
        req, proof, authority = self.sample("iam")
        digest = proof["subject"].split("@")[1]
        for ref in ("fixture.invalid/iam:latest", "fixture.invalid/iam:tag@" + digest,
                    "fixture.invalid/hive@" + digest, "fixture.invalid/iam@" + digest[:-1],
                    "fixture.invalid/iam@" + digest.upper(), "fixture.invalid/iam@" + digest + "\n"):
            fresh = {**proof, "subject": ref, "provenanceSubject": ref, "sbomSubject": ref}
            req["podSpec"]["containers"][0]["image"] = ref
            self.assertFalse(self.policy.matches_fixture("iam", req, fresh, authority), ref)

    def test_denies_container_overrides_and_weaker_security_or_health(self):
        req, proof, authority = self.sample("iam")
        for section, key, value in (
            ("pod", "initContainers", [{}]), ("pod", "ephemeralContainers", [{}]),
            ("pod", "hostNetwork", True), ("pod", "readinessGates", []),
            ("pod", "automountServiceAccountToken", True), ("pod", "containers", []),
            ("security", "runAsUser", 0), ("security", "readOnlyRootFilesystem", 1),
            ("security", "allowPrivilegeEscalation", True), ("security", "privileged", True),
            ("security", "capabilities", {"drop": ["ALL"], "add": ["SYS_ADMIN"]}),
            ("security", "seccompProfile", {"type": "Unconfined"}),
            ("app", "args", ["up"]), ("app", "command", ["/app/migration"]),
            ("app", "lifecycle", {"postStart": {"exec": {}}}),
            ("app", "startupProbe", {"exec": {}}), ("app", "readinessProbe", {"exec": {}}),
            ("app", "livenessProbe", {"exec": {}}), ("app", "volumeMounts", []),
            ("check", "verifyChain", False), ("check", "verifyServerName", False),
            ("check", "clientKey", ""), ("check", "caFile", ""), ("check", "path", "/"),
        ):
            with self.subTest(section=section, key=key):
                altered = copy.deepcopy(req)
                pod = altered["podSpec"]
                app = pod["containers"][0]
                destination = {"pod": pod, "app": app, "security": app["securityContext"],
                               "check": altered["externalReadiness"]}[section]
                destination[key] = value
                self.assertFalse(self.policy.matches_fixture("iam", altered, proof, authority))


if __name__ == "__main__":
    unittest.main()
