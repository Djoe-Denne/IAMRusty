"""Offline contracts for real browser companion provisioning and admission."""
import copy
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock

import yaml

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "ops/tests/k6/ci"))
import artifacts
import campaign as c
import inputs
import recovery_mesh
from directory_material import DirectoryMaterial
from binaries import Refused
from pki import COMPANIONS, mesh_hostname


class CompanionTests(unittest.TestCase):
    def test_logout_correlates_k6_success_with_one_upstream_request_per_companion(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            parent = c.Campaign(Mock(directory=root, state={"run_id": "a" * 32}))
            before = {f"cluster.{service}.upstream_rq_total": 10 for service in COMPANIONS}
            after = {key: value + 1 for key, value in before.items()}
            parent.snapshot = Mock(side_effect=[before, after])
            parent.scenario = Mock()
            self.assertEqual(parent.run_browser_logout({"email": "fixture"}),
                             {service: 1 for service in COMPANIONS})
            parent.scenario.assert_called_once_with("auth-browser-logout", browser_account={"email": "fixture"})
            after["cluster.hive.upstream_rq_total"] += 1
            parent.snapshot.side_effect = [before, after]
            with self.assertRaisesRegex(Refused, "E2E_BROWSER_LOGOUT_UPSTREAM"):
                parent.run_browser_logout({"email": "fixture"})

    def test_every_catalogue_entry_path_requires_the_companion_bundle(self):
        for event in ("push", "issue_comment", "workflow_dispatch"):
            for old_option in (None, "false", "true"):
                env = {"GITHUB_EVENT_NAME": event}
                if old_option is not None:
                    env["K6_RECOVERY_WORKLOADS"] = old_option
                self.assertEqual(set(artifacts.qualification_roles(env)),
                                 {"iam", "oauth", "ext-authz", "recovery"})
        with self.assertRaisesRegex(Refused, "BUILD_JOB_NOT_SUCCESSFUL"):
            artifacts.validate_jobs([{"name": name, "status": "completed", "conclusion": "success"}
                                     for name in artifacts.ROLES.values() if name != "Build (Monolith)"])

    def test_companion_routes_enable_browser_check_without_changing_anonymous_reads(self):
        config = yaml.safe_load((ROOT / "ops/tests/k6/ci/config/envoy.yaml").read_text())
        original = copy.deepcopy(config)
        recovery_mesh.add_companions(config, "a" * 32)
        routes = recovery_mesh.routes(config, "ci_browser")
        for prefix in ("/iam/internal/directory-enrollment/", "/hive/internal/directory/",
                       "/iam/internal/verified-address/", "/hive/internal/authorization/",
                       "/manifesto/internal/authorization/"):
            matches = [r for r in routes if prefix.startswith(r["match"].get("prefix", "no-prefix"))]
            self.assertEqual(matches[0].get("direct_response"), {"status": 404})
        for cluster in COMPANIONS:
            protected, = [r for r in routes if r.get("route", {}).get("cluster") == cluster
                          and r["match"].get("prefix")]
            self.assertTrue(protected["typed_per_filter_config"]["envoy.filters.http.ext_authz"]["disabled"])
            self.assertEqual(protected["typed_per_filter_config"]["oodhive.browser_authz"]["check_settings"], {})
        anonymous = [r for r in routes if r.get("name", "").startswith("anonymous_optional_")]
        self.assertEqual(len(anonymous), 2)
        self.assertTrue(all("oodhive.browser_authz" not in r["typed_per_filter_config"] for r in anonymous))
        baseline = [
            r for r in routes
            if r["match"].get("prefix") not in (
                "/iam/internal/verified-address/",
                "/hive/internal/authorization/",
                "/manifesto/internal/authorization/",
            )
        ]
        self.assertEqual(baseline[:len(recovery_mesh.routes(original, "ci_browser"))],
                         recovery_mesh.routes(original, "ci_browser"))
        for cluster in config["static_resources"]["clusters"][-3:]:
            expected = mesh_hostname("a" * 32, cluster["name"])
            self.assertEqual(cluster["transport_socket"]["typed_config"]["sni"], expected)

    def test_standalone_deployments_migrate_separate_databases_and_use_only_verifier_material(self):
        with tempfile.TemporaryDirectory() as tmp:
            campaign = Mock()
            campaign.root = Path(tmp)
            values = inputs.fresh("a" * 32)
            campaign.state = {"name": values["name"], "run_id": values["run_id"], "cluster": "fixture",
                              "images": {"roles": {"recovery": {"tag": "verified-recovery"}}},
                              "values": values}
            pki = campaign.root / "private/pki"
            pki.mkdir(parents=True)
            for role in COMPANIONS:
                for suffix in ("crt", "key"):
                    (pki / f"mesh-{role}.{suffix}").write_text("fixture")
            for name in ("ca.crt", "ca-bundle.crt"):
                (pki / name).write_text("fixture")
            for role in (
                "hive-fence", "hive-provisioning", "hive-address", "manifesto-access",
                "sentinel-projection", "manifesto-authz",
            ):
                (pki / f"{role}.key").write_text("fixture")
                (pki / f"{role}.crt").write_text("-----BEGIN CERTIFICATE-----\nZml4dHVyZQ==\n-----END CERTIFICATE-----\n")
            campaign.directory_material = DirectoryMaterial(pki, values["run_id"])
            campaign.sql.return_value = "t"
            recovery_mesh.create_companions(campaign)
            # 3 CREATE DATABASE + 3 NOBYPASSRLS role provisions + 3 live post-rollout RLS verifications
            self.assertEqual(campaign.sql.call_count, 9)
            self.assertEqual(campaign.rollout.call_count, 3)
            create_db_sql = {call.args[0] for call in campaign.sql.call_args_list[:6]
                             if call.args[0].startswith("CREATE DATABASE")}
            self.assertEqual(create_db_sql,
                             {f'CREATE DATABASE "{campaign.state["values"]["database"]}_{service}";'
                              for service in COMPANIONS})
            role_sql = [call.args[0] for call in campaign.sql.call_args_list[:6]
                        if "NOBYPASSRLS" in call.args[0]]
            self.assertEqual(len(role_sql), 3)
            for service in COMPANIONS:
                self.assertTrue(any(f"CREATE ROLE {service}_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS" in q
                                    for q in role_sql))
            verify_calls = campaign.sql.call_args_list[6:]
            self.assertEqual([call.args[1] for call in verify_calls],
                             [f'{campaign.state["values"]["database"]}_{service}' for service in COMPANIONS])
            for call, service in zip(verify_calls, COMPANIONS, strict=True):
                self.assertIn(f"rolname = '{service}_app'", call.args[0])
                self.assertIn("NOT rolsuper AND NOT rolbypassrls", call.args[0])
                self.assertIn("c.relrowsecurity AND c.relforcerowsecurity", call.args[0])
            # The gateway needs this image before the companion deployments.
            # Bootstrap loads it once, alongside the other admitted images.
            campaign.r.cli.assert_not_called()
            edge = {"spec": {"template": {"spec": {"containers": [{"name": "envoy"}]}}}}
            recovery_mesh.attach_web(edge, "verified-recovery")
            web = edge["spec"]["template"]["spec"]["containers"][1]
            self.assertEqual(web["image"], "verified-recovery")
            self.assertEqual(web["command"], ["/app/bin/aiforall-web"])
            self.assertEqual(web["volumeMounts"], [])
            self.assertIn({"name": "RUN_ENV", "value": "local"}, web["env"])
            self.assertIn({"name": "AIFORALL_WEB_BIND", "value": "127.0.0.1:8085"}, web["env"])
            deployments = [call.args[0] for call in campaign.create.call_args_list
                           if call.args[0]["kind"] == "Deployment"]
            self.assertEqual(len(deployments), 3)
            common = campaign.secret.call_args_list[0].args[1]
            self.assertNotIn("k6.toml", common)
            for service in COMPANIONS:
                self.assertIn(f"{service}-app-password", common)
                self.assertNotEqual(common[f"{service}-app-password"], values["database_password"])
            hive_name, hive_files = campaign.secret.call_args_list[1].args
            hive_config = tomllib.loads(hive_files["k6.toml"])
            self.assertEqual(hive_config["database"]["creds"], {"username": "", "password": ""})
            self.assertNotIn(values["database_password"], hive_files["k6.toml"])
            self.assertTrue(hive_config["work_administration_enabled"])
            self.assertEqual(hive_config["logging"]["filter"], "error")
            self.assertTrue(hive_config["directory_enrollment"]["provisioning"])
            self.assertEqual(hive_config["server"]["port"], 0, "private directory decisions require TLS-only Hive")
            self.assertEqual(hive_config["openfga"]["port"], 8080)
            self.assertNotIn("close-token", hive_files)
            self.assertNotIn("link-token", hive_files)
            self.assertIn("control-token", hive_files)
            self.assertNotIn("decision-token", hive_files)
            self.assertEqual(hive_files["hive-address.pem"], campaign.directory_material.identity("hive-address"))
            self.assertEqual(hive_config["queue"]["queues"]["invitation_created"], ["telegraph-events"])
            manifesto_name, manifesto_files = campaign.secret.call_args_list[2].args
            self.assertEqual(
                set(manifesto_files),
                {"k6.toml", "decision-token", "content-token", "decision.pem", "manifesto-authz.pem"},
            )
            self.assertEqual(
                manifesto_files["manifesto-authz.pem"],
                campaign.directory_material.identity("manifesto-authz"),
            )
            manifesto_config = tomllib.loads(manifesto_files["k6.toml"])
            self.assertEqual(
                hive_config["authorization"]["sentinel_san"],
                f"{values['name']}-sentinel-projection.aiforall-local-full.svc.cluster.local",
            )
            self.assertEqual(
                hive_config["authorization"]["manifesto_san"],
                f"{values['name']}-manifesto-authz.aiforall-local-full.svc.cluster.local",
            )
            self.assertEqual(hive_config["authorization"]["wake"]["channel"], "authz:v1:wake:hive")
            self.assertEqual(manifesto_config["authorization"]["wake"]["channel"], "authz:v1:wake:manifesto")
            self.assertEqual(manifesto_config["authorization"]["wake"]["hive_channel"], "authz:v1:wake:hive")
            self.assertNotEqual(manifesto_files["content-token"], manifesto_files["decision-token"])
            self.assertNotIn("content-token", hive_files)
            self.assertEqual(tomllib.loads(manifesto_files["k6.toml"])["queue"]["queues"]["project_created"],
                             ["sentinel-sync-events"])
            self.assertIn("directory_access", tomllib.loads(manifesto_files["k6.toml"]))
            self.assertEqual(hive_config["queue"]["queues"]["organization_created"], ["sentinel-sync-events"])
            self.assertNotIn("platform-signing.pem", common)
            self.assertEqual(hive_config["iam_service"]["base_url"],
                             "https://iam.aiforall-local-full.svc.cluster.local:8443")
            telegraph = dict(call.args for call in campaign.secret.call_args_list)[values["name"] + "-companions-telegraph"]
            config = tomllib.loads(telegraph["k6.toml"])
            self.assertEqual(config["queue"]["default_queues"], ["telegraph-events"])
            self.assertEqual(config["queue"]["queues"], {"notification_created": ["sentinel-sync-events"]})
            events = config["queues"]["telegraph-events"]
            self.assertCountEqual(events["events"], ["user_signed_up", "password_reset_requested",
                                                     "profile_email_verification_requested", "invitation_created"])
            for event in events["events"]:
                self.assertEqual(events[event]["modes"], ["email"])
            self.assertEqual(config["communication"]["email"]["provider"], "smtp")
            self.assertEqual(config["communication"]["email"]["smtp"],
                             {"host": "127.0.0.1", "port": 1025, "use_tls": False})
            self.assertEqual(config["communication"]["template"]["template_dir"], "/app/resources/templates")
            self.assertEqual(config["communication"]["template"]["descriptor_dir"], "/app/resources/communication_descriptor")
            self.assertEqual(config["reset_delivery"]["base_url"],
                             "https://iam.aiforall-local-full.svc.cluster.local:8443/iam")
            self.assertNotIn("token_file", config["reset_delivery"])
            self.assertEqual(config["reset_delivery"]["ca_file"], "/app/certs/ca.crt")
            self.assertEqual(config["reset_delivery"]["client_identity_file"], "/app/config/reset.pem")
            self.assertEqual(telegraph["reset.pem"], campaign.directory_material.identity("mesh-telegraph"))
            self.assertEqual(manifesto_config["server"]["port"], 0, "mandatory mTLS forbids plaintext dual-bind")
            self.assertEqual(config["server"]["port"], 0, "mandatory mTLS forbids plaintext dual-bind")
            for deployment in deployments:
                spec = deployment["spec"]["template"]["spec"]
                main, *auxiliary = spec["containers"]
                service = main["name"]
                self.assertEqual([x["name"] for x in auxiliary], ["mailhog"] if service == "telegraph" else [])
                mounted = next(v for v in spec["volumes"] if v["name"] == "config")
                self.assertEqual(mounted["secret"]["secretName"] == hive_name, service == "hive")
                self.assertEqual(mounted["secret"]["secretName"] == manifesto_name, service == "manifesto")
                self.assertEqual(main["image"], "verified-recovery")
                self.assertEqual(main["command"], [f"/app/bin/{service}-service"])
                self.assertFalse(spec["automountServiceAccountToken"])
                if service == "hive":
                    self.assertEqual(deployment["spec"]["strategy"], {"type": "Recreate"})
                self.assertEqual(main["readinessProbe"]["tcpSocket"], {"port": "https"})
                self.assertNotIn("httpGet", main["readinessProbe"])
                self.assertEqual(main["ports"], [{"name": "https", "containerPort": 8443}])
                env = {item["name"]: item for item in main["env"]}
                prefix = service.upper()
                self.assertEqual(
                    env[prefix + "_OPENFGA__API_TOKEN"]["valueFrom"]["secretKeyRef"],
                    {"name": "openfga-authn", "key": "token"},
                )
                volumes = {item["name"]: item for item in spec["volumes"]}
                if service == "telegraph":
                    self.assertEqual(env["TELEGRAPH_DELIVERY_PRIVATE_KEY_FILE"]["value"], "/app/delivery/key")
                    self.assertEqual(env["TELEGRAPH_INVITATION_LANDING_URL"]["value"],
                                     "https://127.0.0.1:18443/invitations")
                    self.assertEqual(env["TELEGRAPH__TEMPLATE__RESET_PASSWORD_URL"]["value"],
                                     "https://127.0.0.1:18443/reset-password")
                    self.assertEqual(volumes["delivery"]["secret"]["secretName"], values["name"] + "-delivery-private")
                    self.assertNotIn("reset", volumes)
                    self.assertEqual(volumes["resources"]["configMap"]["name"], values["name"] + "-mail-resources")
                    self.assertNotIn("admission", volumes)
                    self.assertTrue(all(m["readOnly"] for m in main["volumeMounts"]))
                else:
                    self.assertTrue({"delivery", "reset", "resources"}.isdisjoint(volumes))
                    self.assertNotIn("TELEGRAPH_DELIVERY_PRIVATE_KEY_FILE", env)
                    self.assertEqual(volumes["admission"]["secret"]["secretName"],
                                     values["name"] + "-admission-" + service)
                    self.assertEqual(env[prefix + "_ADMISSION_REDIS_URL"]["value"],
                                     "rediss://redis.aiforall-local-full.svc.cluster.local:6379")
                    self.assertEqual(env[prefix + "_ADMISSION_KEY_FILE"]["value"], "/app/admission/key")
                if service == "hive":
                    self.assertEqual(env["HIVE_OPENFGA__CACHE_TTL_SECONDS"]["value"], "15")
                    self.assertEqual(volumes["authz"]["secret"]["secretName"], values["name"] + "-authz-hive")
                    self.assertEqual(env["HIVE_VERIFIED_ADDRESS__ORIGIN"]["value"],
                                     "https://iam.aiforall-local-full.svc.cluster.local:8443")
                    self.assertEqual(env["HIVE_VERIFIED_ADDRESS__IAM_CA_FILE"]["value"], "/app/certs/ca.crt")
                    self.assertEqual(env["HIVE_VERIFIED_ADDRESS__IDENTITY_FILE"]["value"], "/app/config/hive-address.pem")
                    self.assertEqual(env["HIVE_DELIVERY_PUBLIC_KEY"]["valueFrom"]["secretKeyRef"],
                                     {"name": values["name"] + "-delivery-public", "key": "key"})
                else:
                    if service == "manifesto":
                        self.assertEqual(volumes["authz"]["secret"]["secretName"], values["name"] + "-authz-manifesto")
                    self.assertNotIn(prefix + "_OPENFGA__CACHE_TTL_SECONDS", env)
                self.assertEqual(env[prefix + "_SERVER__TLS_REQUIRE_CLIENT_CERT"]["value"], "true")
                self.assertEqual(env[prefix + "_AUTH__MESH__TRUSTED_GATEWAY_SAN"]["value"], "envoy-mesh")
                self.assertEqual(env[prefix + "_DATABASE__DB"]["value"], campaign.state["values"]["database"] + "_" + service)
                self.assertEqual(env[prefix + "_DATABASE__CREDS__USERNAME"]["value"], f"{service}_app")
                self.assertEqual(
                    env[prefix + "_DATABASE__CREDS__PASSWORD"]["valueFrom"]["secretKeyRef"],
                    {"name": values["name"] + "-companions", "key": f"{service}-app-password"},
                )
                migration, = spec["initContainers"]
                self.assertEqual(migration["command"], ["/app/bin/" + service + "migration", "up"])
                self.assertEqual(migration["volumeMounts"], [recovery_mesh.TLS_MOUNT])
                migration_env = {item["name"]: item for item in migration["env"]}
                self.assertEqual(migration_env["DATABASE_URL"]["valueFrom"]["secretKeyRef"]["key"],
                                 service + "-database-url")
                if service == "hive":
                    self.assertEqual(migration_env["HIVE_DELIVERY_PUBLIC_KEY"], env["HIVE_DELIVERY_PUBLIC_KEY"])
                self.assertNotIn("delivery-private", str(migration))
                self.assertFalse(any("signing" in str(volume) for volume in spec["volumes"]))

            recovery_mesh.create_projection(campaign)
            projection_dep = campaign.create.call_args.args[0]
            projection_env = {item["name"]: item for item in projection_dep["spec"]["template"]["spec"]["containers"][0]["env"]}
            self.assertEqual(
                projection_env["SENTINEL_SYNC_OPENFGA__API_TOKEN"]["valueFrom"]["secretKeyRef"],
                {"name": "openfga-authn", "key": "token"},
            )
            projection_secret = campaign.secret.call_args.args[1]
            worker = tomllib.loads(projection_secret["sentinel-sync.toml"])
            self.assertEqual(
                projection_secret["sentinel-projection.pem"],
                campaign.directory_material.identity("sentinel-projection"),
            )
            self.assertEqual(
                worker["authorization"]["hive"]["origin"],
                f"https://{mesh_hostname(values['run_id'], 'hive')}:8443",
            )
            self.assertEqual(
                worker["authorization"]["manifesto"]["origin"],
                f"https://{mesh_hostname(values['run_id'], 'manifesto')}:8443",
            )
            iam = tomllib.loads(inputs.configuration(values)[0]["iam"])
            # RustyCog does not infer a custom SQS endpoint from a cluster FQDN.
            for service in (hive_config, worker, iam, config):
                self.assertEqual(service["queue"].get("endpoint_url"),
                                 "https://localstack.aiforall-local-full.svc.cluster.local:4566")
            self.assertEqual(worker["queue"]["default_queues"],
                             hive_config["queue"]["queues"]["organization_created"])
            self.assertEqual(iam["queue"]["default_queues"], ["user-events"])

            campaign.reset_mock()
            campaign.sql.return_value = "t"
            campaign.state["shard"] = "enterprise-custody"
            recovery_mesh.create_companions(campaign)
            private = dict(item.args for item in campaign.secret.call_args_list)
            for name in (manifesto_name, hive_name):
                self.assertEqual(tomllib.loads(private[name]["k6.toml"])["logging"]["filter"],
                                 "error,rustycog_framework::command::registry=info")
            queues = tomllib.loads(private[manifesto_name]["k6.toml"])["queue"]["queues"]
            self.assertEqual(queues["member_added"], ["sentinel-sync-events"])
            manifesto, = [call.args[0] for call in campaign.create.call_args_list
                          if call.args[0]["kind"] == "Deployment"
                          and call.args[0]["metadata"]["name"].endswith("-mesh-manifesto")]
            main, = manifesto["spec"]["template"]["spec"]["containers"]
            ttl, = [entry for entry in main["env"] if entry["name"] == "MANIFESTO_OPENFGA__CACHE_TTL_SECONDS"]
            self.assertEqual(ttl["value"], "15")

            campaign.reset_mock()
            campaign.sql.return_value = "t"
            campaign.state["shard"] = "browser-protection"
            recovery_mesh.create_companions(campaign, mail_only=True)
            self.assertEqual(campaign.sql.call_count, 3)
            self.assertEqual(campaign.sql.call_args_list[0].args[0],
                             f'CREATE DATABASE "{values["database"]}_telegraph";')
            self.assertIn("CREATE ROLE telegraph_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS",
                          campaign.sql.call_args_list[1].args[0])
            self.assertEqual(campaign.sql.call_args_list[2].args[1], f'{values["database"]}_telegraph')
            campaign.rollout.assert_called_once_with(values["name"] + "-mesh-telegraph")
            self.assertNotIn("hive-address.pem", str(campaign.secret.call_args_list))
            self.assertNotIn("iam-token", str(campaign.secret.call_args_list))
            deployment, = [call.args[0] for call in campaign.create.call_args_list
                           if call.args[0]["kind"] == "Deployment"]
            self.assertEqual([c["name"] for c in deployment["spec"]["template"]["spec"]["containers"]],
                             ["telegraph", "mailhog"])

            # Fail closed when live RLS verification returns false.
            campaign.reset_mock()
            campaign.sql.return_value = "f"
            with self.assertRaisesRegex(Refused, "E2E_LIVE_RLS_ENFORCEMENT_TELEGRAPH"):
                recovery_mesh.create_companions(campaign, mail_only=True)


if __name__ == "__main__":
    unittest.main()
