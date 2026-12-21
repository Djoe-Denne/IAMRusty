"""Offline provisioning contracts. No cluster, OpenSSL process or network."""

import json
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, call, patch
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import work_connect_bridge as bridge
from binaries import RECOVERY_ROLE, Refused
from runtime import NS


RUN = "a" * 32
NAME = "k6-" + RUN
DATABASE = "k6_" + RUN + "_work"
ORIGIN = "https://127.0.0.1:18446"
IMAGE = "local/k6-recovery:k6-123-1"
CLIENTS = {"northwind": "a" * 43, "northwindsso": "b" * 43}
PEERS = {
    "ldap_endpoint": f"ldaps://{NAME}-ldap.{NS}.svc.cluster.local:6360",
    "ldap_ca": "directory certificate",
    "saml_metadata": "<EntityDescriptor/>",
    "saml_certificate": "metadata signer",
    "saml_entity_id": "https://sso.example.org/idp",
}


def discovery(slug):
    issuer = ORIGIN + "/work-connect/" + slug
    return {"issuer": issuer, "authorization_endpoint": issuer + "/authorize",
            "token_endpoint": issuer + "/token", "jwks_uri": issuer + "/jwks",
            "scopes_supported": ["openid"], "response_types_supported": ["code"],
            "subject_types_supported": ["pairwise"], "id_token_signing_alg_values_supported": ["RS256"],
            "token_endpoint_auth_methods_supported": ["client_secret_basic"],
            "grant_types_supported": ["authorization_code"], "code_challenge_methods_supported": ["S256"]}


class BridgeTests(unittest.TestCase):
    def test_only_registered_saml_posts_have_the_workconnect_acs_budget(self):
        for enterprise, slug in ((False, "northwindsso"), (True, "lyra")):
            with self.subTest(enterprise=enterprise):
                config = json.loads(bridge._envoy_config(18448 if enterprise else 18446, enterprise=enterprise))
                listener, = config["static_resources"]["listeners"]
                manager = listener["filter_chains"][0]["filters"][0]["typed_config"]
                self.assertEqual(manager["http_filters"][0]["typed_config"]["max_request_bytes"], 16384)
                host, = manager["route_config"]["virtual_hosts"]
                overrides = [entry for entry in host["routes"] if "typed_per_filter_config" in entry]
                self.assertEqual(len(overrides), 1)
                self.assertEqual(overrides[0], {
                    "match": {"path": f"/work-connect/{slug}/acs", "headers": [
                        {"name": ":method", "string_match": {"exact": "POST"}}]},
                    "route": {"cluster": "work-connect"},
                    "typed_per_filter_config": {"envoy.filters.http.buffer": {
                        "@type": "type.googleapis.com/envoy.extensions.filters.http.buffer.v3.BufferPerRoute",
                        "buffer": {"max_request_bytes": 524288},
                    }},
                })
                self.assertFalse(any("/scim/" in entry["match"]["path"] for entry in host["routes"]))

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.campaign = Mock(root=Path(tmp.name).resolve(), state={
            "name": NAME, "run_id": RUN, "values": {"database": "k6_" + RUN},
            "images": {"roles": {RECOVERY_ROLE: {
                "tag": IMAGE, "abi": {"resolution": "PASS", "paths": ["/app/bin/work-connect-service"]}}}},
        })
        self.pki = self.campaign.root / "private/pki"
        self.pki.mkdir(parents=True)
        (self.pki / "ca.crt").write_bytes(b"campaign trust")
        (self.pki / "ca.key").write_bytes(b"never mount")
        self.campaign.r.cli.side_effect = self.openssl

    def openssl(self, tool, args):
        self.assertEqual(tool, "openssl")
        self.assertIsInstance(args, list)
        if args[0] == "rand":
            self.assertEqual(args, ["rand", "-hex", "32"])
            return b"c" * 64 + b"\n"
        if args[0] == "x509":
            self.assertEqual(args[args.index("-CA") + 1], str(self.pki / "ca.crt"))
            self.assertEqual(args[args.index("-CAkey") + 1], str(self.pki / "ca.key"))
            self.assertIn("IP:127.0.0.1", Path(args[args.index("-extfile") + 1]).read_text())
        if args[0] == "req":
            key = Path(args[args.index("-keyout") + 1])
            key.write_bytes(key.name.encode())
        output = Path(args[args.index("-out") + 1])
        output.write_bytes(output.name.encode())
        return b""

    def provision(self, origin=ORIGIN, peers=PEERS, clients=CLIENTS):
        return bridge.create_bridge(self.campaign, bridge_origin=origin, peers=peers, clients=clients)

    @patch.object(bridge, "_admit")
    def test_only_one_secret_and_standalone_workload_after_writer_setup(self, admit):
        self.assertIsNone(self.provision())
        campaign = self.campaign
        campaign.secret.assert_called_once()
        campaign.create.assert_called_once()
        secret, data = campaign.secret.call_args.args
        deployment, = campaign.create.call_args.args
        self.assertEqual(deployment["kind"], "Deployment")
        self.assertEqual(deployment["metadata"]["name"], NAME + "-work-connect")
        template = deployment["spec"]["template"]
        self.assertEqual(template["metadata"]["labels"]["aiforall.dev/k6-role"], "work-connect")
        self.assertEqual(template["metadata"]["labels"]["aiforall.dev/k6-run"], RUN)
        pod = template["spec"]
        self.assertFalse(pod["automountServiceAccountToken"])
        container, sidecar = pod["containers"]
        self.assertEqual(container["image"], IMAGE)
        self.assertEqual(container["imagePullPolicy"], "Never")
        self.assertEqual(container["command"], ["/app/bin/work-connect-service"])
        probe = container["readinessProbe"]["exec"]["command"]
        self.assertIn("--cacert", probe)
        self.assertIn("127.0.0.1:18446:127.0.0.1:9443", probe)
        self.assertIn(ORIGIN + "/work-connect/ready", probe)
        mount, = container["volumeMounts"]
        volume, proxy_volume = pod["volumes"]
        self.assertTrue(mount["readOnly"])
        self.assertEqual(mount["name"], volume["name"])
        self.assertEqual(volume["secret"]["secretName"], secret)
        main_files = {i["path"] for i in volume["secret"]["items"]}
        proxy_files = {i["path"] for i in proxy_volume["secret"]["items"]}
        self.assertEqual(proxy_files, {"ca.crt", "pilot.crt", "pilot.key", "envoy.json"})
        self.assertEqual(main_files & proxy_files, {"ca.crt"})
        self.assertEqual(main_files | proxy_files, set(data))
        self.assertEqual(proxy_volume["secret"]["secretName"], secret)
        self.assertEqual(sidecar["volumeMounts"], [
            {"name": proxy_volume["name"], "mountPath": "/run/pilot", "readOnly": True}])
        self.assertEqual(sidecar["env"], [])
        self.assertEqual(sidecar["securityContext"]["capabilities"]["drop"], ["ALL"])
        self.assertTrue(sidecar["securityContext"]["readOnlyRootFilesystem"])
        self.assertFalse(sidecar["securityContext"]["allowPrivilegeEscalation"])
        lock = Path(bridge.__file__).with_name("fixtures.lock.json")
        self.assertEqual(sidecar["image"], json.loads(lock.read_bytes())["envoy"])
        self.assertIn("--disable-hot-restart", sidecar["command"])
        self.assertEqual(sidecar["command"][sidecar["command"].index("--log-level") + 1], "off")
        self.assertNotIn(b"never mount", data.values())
        env = {e["name"]: e["value"] for e in container["env"]}
        self.assertEqual(env["WORK_CONNECT_CONFIG"], mount["mountPath"] + "/work-connect.toml")
        config = tomllib.loads(data["work-connect.toml"])
        self.assertEqual(config["origin"], ORIGIN)
        server = config["server"]
        self.assertTrue(server["tls_enabled"])
        self.assertEqual((server["port"], server["tls_port"]), (0, 8443))

        def mounted(path):
            self.assertTrue(path.startswith(mount["mountPath"] + "/"))
            return data[path.removeprefix(mount["mountPath"] + "/")]

        self.assertEqual(server["host"], "127.0.0.1")
        self.assertEqual(mounted(server["tls_key_path"]), b"tls.key")
        self.assertNotEqual(data["pilot.key"], mounted(server["tls_key_path"]))
        self.assertTrue(mounted(server["tls_cert_path"]))
        writer = urlsplit(mounted(config["database_url_file"]))
        self.assertEqual((writer.hostname, writer.path), (f"postgres.{NS}.svc.cluster.local", "/" + DATABASE))
        self.assertEqual(writer.username, DATABASE)
        self.assertEqual(writer.password, "c" * 64)
        params = parse_qs(writer.query)
        self.assertEqual(params["sslmode"], ["verify-full"])
        self.assertEqual(mounted(params["sslrootcert"][0]), b"campaign trust")
        sql = "\n".join(c.args[0] for c in campaign.sql.call_args_list)
        self.assertIn(f"CREATE ROLE {DATABASE} LOGIN", sql)
        self.assertIn(f"CREATE DATABASE {DATABASE};", sql)
        self.assertIn(f"REVOKE ALL ON DATABASE {DATABASE} FROM PUBLIC", sql)
        self.assertIn(call(f"GRANT USAGE, CREATE ON SCHEMA public TO {DATABASE};", DATABASE),
                      campaign.sql.call_args_list)
        self.assertNotIn(writer.password, json.dumps(deployment))
        self.assertNotIn(writer.password, json.dumps(campaign.state))
        campaign.rollout.assert_called_once_with(NAME + "-work-connect")
        campaign.forward.assert_called_once_with("work-connect", 18446, 9443)
        admit.assert_called_once_with(self.pki / "ca.crt", 18446)

    @patch.object(bridge, "_admit")
    def test_exact_origin_callbacks_and_closed_routes_to_one_verified_loopback(self, _):
        self.provision()
        data = self.campaign.secret.call_args.args[1]
        config = json.loads(data["envoy.json"])
        self.assertEqual(set(config), {"static_resources"})
        self.assertNotIn("access_log", data["envoy.json"])
        listener, = config["static_resources"]["listeners"]
        cluster, = config["static_resources"]["clusters"]
        self.assertEqual(listener["address"]["socket_address"], {"address": "127.0.0.1", "port_value": 9443})
        chain, = listener["filter_chains"]
        tls = chain["transport_socket"]["typed_config"]
        self.assertTrue(tls["@type"].endswith(".DownstreamTlsContext"))
        self.assertEqual(tls["common_tls_context"]["tls_certificates"], [{
            "certificate_chain": {"filename": "/run/pilot/pilot.crt"},
            "private_key": {"filename": "/run/pilot/pilot.key"}}])
        self.assertEqual(cluster["type"], "STATIC")
        group, = cluster["load_assignment"]["endpoints"]
        upstream, = group["lb_endpoints"]
        self.assertEqual(upstream["endpoint"]["address"]["socket_address"],
                         {"address": "127.0.0.1", "port_value": 8443})
        tls = cluster["transport_socket"]["typed_config"]
        self.assertTrue(tls["@type"].endswith(".UpstreamTlsContext"))
        self.assertEqual(tls["common_tls_context"], {"validation_context": {
            "trusted_ca": {"filename": "/run/pilot/ca.crt"},
            "match_typed_subject_alt_names": [{"san_type": "IP_ADDRESS", "matcher": {"exact": "127.0.0.1"}}]}})
        manager, = chain["filters"]
        connection = manager["typed_config"]
        self.assertEqual(connection["common_http_protocol_options"]["headers_with_underscores_action"],
                         "REJECT_REQUEST")
        self.assertEqual(connection["http_filters"][0]["name"], "envoy.filters.http.buffer")
        self.assertEqual(connection["http_filters"][0]["typed_config"]["max_request_bytes"], 16384)
        host, = manager["typed_config"]["route_config"]["virtual_hosts"]
        self.assertEqual(host["domains"], ["127.0.0.1:18446"])
        forwarded, landings = set(), set()
        for route in host["routes"]:
            match = route["match"]
            self.assertEqual(set(match), {"path", "headers"})
            method, = match["headers"]
            self.assertEqual(method["name"], ":method")
            operation = (method["string_match"]["exact"], match["path"])
            if "route" in route:
                self.assertEqual(route["route"], {"cluster": cluster["name"]})
                forwarded.add(operation)
                continue
            landings.add(operation)
            self.assertEqual(route["direct_response"]["status"], 200)
            body = route["direct_response"]["body"]["inline_string"]
            self.assertTrue(body.startswith("<!doctype html>"))
            self.assertNotIn("<script", body)
            headers = {h["header"]["key"]: h["header"]["value"] for h in route["response_headers_to_add"]}
            self.assertEqual(headers["content-type"], "text/html; charset=utf-8")
            self.assertEqual(headers["cache-control"], "no-store")
            self.assertEqual(headers["referrer-policy"], "no-referrer")
        self.assertEqual(landings, {("GET", f"/fixture/{slug}/callback") for slug in CLIENTS})
        expected = {("GET", "/work-connect/ready"), ("POST", "/work-connect/northwind/ldap"),
                    ("POST", "/work-connect/northwindsso/acs")}
        for slug in CLIENTS:
            expected.add(("POST", f"/work-connect/{slug}/token"))
            expected.update(("GET", f"/work-connect/{slug}/{path}")
                            for path in (".well-known/openid-configuration", "jwks", "authorize"))
        self.assertEqual(forwarded, expected)
        self.assertEqual(len(host["routes"]), len(expected) + 2)

    @patch.object(bridge, "_admit")
    def test_exact_pilot_registrations_and_distinct_signers(self, _):
        self.provision()
        data = self.campaign.secret.call_args.args[1]
        entries = tomllib.loads(data["work-connect.toml"])["connections"]
        self.assertEqual([entry["slug"] for entry in entries], list(CLIENTS))
        keys = set()
        for item in entries:
            slug = item["slug"]
            self.assertEqual(item["client_id"], slug)
            self.assertEqual(item["redirect_uri"], ORIGIN + "/fixture/" + slug + "/callback")
            self.assertEqual(data[Path(item["client_secret_file"]).name], CLIENTS[slug])
            self.assertNotIn(CLIENTS[slug], data["work-connect.toml"])
            keys.add(data[Path(item["signing_key_file"]).name])
        self.assertEqual(len(keys), 2)
        ldap, saml = [entry["provider"] for entry in entries]
        self.assertEqual((ldap["type"], ldap["endpoint"], ldap["people_dn"]),
                         ("ldap", PEERS["ldap_endpoint"], "dc=example,dc=org"))
        self.assertEqual(data[Path(ldap["ca_file"]).name], PEERS["ldap_ca"])
        self.assertEqual((saml["type"], saml["entity_id"]), ("saml", PEERS["saml_entity_id"]))
        self.assertEqual(data[Path(saml["metadata_file"]).name], PEERS["saml_metadata"])
        self.assertEqual(data[Path(saml["certificate_file"]).name], PEERS["saml_certificate"])
        with self.assertRaises(Refused):
            self.provision()
        self.campaign.secret.assert_called_once()

    @patch("work_connect_peers._leaf", return_value=("dex-test-cert", "dex-private-key"))
    @patch("work_connect_peers.create_nova_directory")
    def test_same_organization_has_isolated_authorities_and_exact_callbacks(self, provision_nova, _leaf):
        primary = dict(PEERS, ldap_endpoint=f"ldaps://{NAME}-openldap.{NS}.svc.cluster.local:6360")
        nova = {"ldap_endpoint": f"ldaps://{NAME}-nova-ldap.{NS}.svc.cluster.local:6360", "ldap_ca": "second CA"}
        provision_nova.return_value = (nova, "n" * 43)
        tenant = "00000000-0000-4000-8000-000000000001"
        campaign = self.campaign
        campaign.work_directory = (primary, "a" * 43)
        campaign.receipt.side_effect = lambda kind, name: {"name": name, "uid": "owned"}
        campaign.r.k.return_value = b'[{"name":"config"}]'
        base = {"development.toml": "", "k6.toml": ""}
        archive = "00000000-0000-4000-8000-000000000002"
        slot = bridge.create_enterprise(campaign, primary, tenant, archive, base, base)
        self.assertEqual(set(slot), {"registration", "connection", "issuer", "second", "saml", "oidc", "archive"})
        self.assertEqual(set(slot["second"]), {"registration", "connection", "issuer", "directory_password"})
        self.assertTrue(slot["second"]["directory_password"] == "n" * 43)
        secrets = dict(c.args for c in campaign.secret.call_args_list)
        material = secrets[NAME + "-work-orion"]
        registrations = tomllib.loads(material["work-connect.toml"])["connections"]
        iam = tomllib.loads(secrets[NAME + "-iam-config-orion"]["k6.toml"])
        oauth = tomllib.loads(secrets[NAME + "-oauth-config-orion"]["k6.toml"])
        self.assertEqual([entry["slug"] for entry in registrations], ["orion", "nova", "lyra", "altair"])
        policies = {entry["slug"]: entry for entry in iam["work_connections"]}
        self.assertEqual({slug: p["protocol"] for slug, p in policies.items()},
                         {"orion": "ldap", "nova": "ldap", "lyra": "saml", "vega": "oidc", "altair": "ldap"})
        for field in ("authority_id", "namespace", "connection_id", "registration_id"):
            self.assertEqual(len({p[field] for p in policies.values()}), 5)
        vendors = {entry["id"]: entry for entry in oauth["providers"]}
        connectors = {entry["id"]: entry for entry in iam["idp"]["connectors"]}
        for entry, directory, fixture in zip(registrations, (primary, nova, None, nova),
                                             (slot, slot["second"], slot["saml"], slot["archive"]), strict=True):
            slug = entry["slug"]
            issuer = f"https://work-orion.{NS}.svc.cluster.local:18448/work-connect/{slug}"
            provider, connector, policy = vendors[slug], connectors[slug], policies[slug]
            self.assertEqual((fixture["issuer"], policy["issuer"], provider["profile"]["issuer"]), (issuer,) * 3)
            expected = archive if slug == "altair" else tenant
            self.assertEqual((entry["organization"], policy["organization_id"]), (expected, expected))
            self.assertEqual((fixture["registration"], fixture["connection"]),
                             (policy["registration_id"], policy["connection_id"]))
            self.assertEqual((entry["client_id"], policy["client_id"], provider["client_id"]), (slug,) * 3)
            callbacks = [f"https://127.0.0.1:18443/iam/api/auth/{slug}/{action}"
                         for action in ("callback", "test-callback", "signup-callback")]
            self.assertEqual([entry[key] for key in ("redirect_uri", "test_redirect_uri", "signup_redirect_uri")], callbacks)
            self.assertEqual(provider["redirect_uris"], callbacks)
            self.assertEqual(connector["redirect_uris"], callbacks)
            self.assertTrue(provider["hmac_secret"] == connector["hmac_secret"])
            self.assertTrue(provider["client_secret"] == material[Path(entry["client_secret_file"]).name])
            if directory is not None:
                self.assertEqual(entry["provider"]["endpoint"], directory["ldap_endpoint"])
                self.assertEqual(material[Path(entry["provider"]["ca_file"]).name], directory["ldap_ca"])
            else:
                self.assertEqual(entry["provider"]["type"], "saml")
                self.assertEqual(material[Path(entry["provider"]["metadata_file"]).name], PEERS["saml_metadata"])
                self.assertEqual(material[Path(entry["provider"]["certificate_file"]).name], PEERS["saml_certificate"])
        dex = json.loads(secrets[NAME + "-dex"]["config.json"])
        self.assertEqual(dex["issuer"], slot["oidc"]["issuer"])
        self.assertEqual(dex["issuer"], vendors["vega"]["profile"]["issuer"])
        self.assertEqual(dex["issuer"], policies["vega"]["issuer"])
        self.assertEqual(dex["staticClients"][0]["redirectURIs"], connectors["vega"]["redirect_uris"])
        self.assertTrue(dex["staticClients"][0]["secret"] == vendors["vega"]["client_secret"])
        self.assertTrue(dex["oauth2"]["pkce"]["enforce"])
        self.assertFalse(dex["oauth2"]["skipApprovalScreen"])
        self.assertEqual(dex["oauth2"]["grantTypes"], ["authorization_code"])
        for field in ("client_secret", "hmac_secret"):
            self.assertEqual(len({vendor[field] for vendor in vendors.values()}), 5)
        self.assertEqual(len({material[Path(e["signing_key_file"]).name] for e in registrations}), 4)
        self.assertNotEqual(policies["orion"]["versions"][0]["approved_fingerprint"],
                            policies["nova"]["versions"][0]["approved_fingerprint"])
        listener, = json.loads(material["envoy.json"])["static_resources"]["listeners"]
        manager = listener["filter_chains"][0]["filters"][0]["typed_config"]
        host, = manager["route_config"]["virtual_hosts"]
        self.assertEqual(host["domains"], [f"work-orion.{NS}.svc.cluster.local:18448"])
        allowed = {(r["match"]["headers"][0]["string_match"]["exact"], r["match"]["path"]) for r in host["routes"]}
        self.assertEqual(allowed, {("GET", "/work-connect/ready"), ("GET", "/work-connect/orion/authorize"),
                                   ("POST", "/work-connect/orion/ldap"), ("GET", "/work-connect/nova/authorize"),
                                   ("POST", "/work-connect/nova/ldap"), ("GET", "/work-connect/lyra/authorize"),
                                   ("POST", "/work-connect/lyra/acs"),
                                   ("GET", "/work-connect/altair/authorize"), ("POST", "/work-connect/altair/ldap")})
        public = json.dumps([campaign.state, [c.args for c in campaign.create.call_args_list]])
        for private in ("n" * 43, "a" * 43, vendors["nova"]["client_secret"], connectors["nova"]["hmac_secret"],
                        vendors["vega"]["client_secret"], "dex-private-key"):
            self.assertFalse(private in public)

    @patch("work_connect_peers._leaf", return_value=("dex-test-cert", "dex-private-key"))
    @patch("work_connect_peers.create_nova_directory")
    def test_ad_contract_keeps_reader_and_automatic_provider_separate(self, provision_nova, _leaf):
        import ad_lab
        campaign = self.campaign
        campaign.state["shard"] = "enterprise-ad"
        primary = dict(PEERS, ldap_endpoint=f"ldaps://{NAME}-openldap.{NS}.svc.cluster.local:6360")
        campaign.work_directory = (primary, "a" * 43)
        campaign.receipt.side_effect = lambda kind, name: {"name": name, "uid": "owned"}
        campaign.r.k.return_value = b'[{"name":"config"}]'
        provision_nova.return_value = ({"ldap_endpoint": f"ldaps://{NAME}-nova-ldap.{NS}.svc.cluster.local:6360",
                                        "ldap_ca": "second CA"}, "n" * 43)
        base = {"development.toml": "", "k6.toml": ""}
        seed = ad_lab.material()
        seed.update(reader="00000000-0000-4000-8000-000000000003", person="00000000-0000-4000-8000-000000000004")
        seed["http_key"] = b"private-test-http-credential"
        campaign.state["samba_image"] = dict(tag="oodhive-k6-samba:" + campaign.state["run_id"], id="sha256:" + "1" * 64)
        peer = {"ldap_endpoint": f"ldaps://{NAME}-ad-contract.{NS}.svc.cluster.local:6360", "ldap_ca": "test CA"}
        with patch.object(ad_lab, "deploy_peer", return_value=peer):
            bridge.create_enterprise(campaign, primary, "00000000-0000-4000-8000-000000000001",
                                     "00000000-0000-4000-8000-000000000002", base, base, ad_seed=seed)
        mounts = dict(c.args for c in campaign.secret.call_args_list)
        work = mounts[NAME + "-work-orion"]
        provider = tomllib.loads(work["work-connect.toml"])["connections"][0]["provider"]
        self.assertEqual(provider["people_dn"], "ou=people,dc=example,dc=org")
        self.assertEqual(provider["type"], "ad_ds")
        self.assertEqual(provider["samba_domain"], "EXAMPLE")
        self.assertEqual(provider["endpoint"], peer["ldap_endpoint"])
        self.assertTrue(work[Path(provider["search_password_file"]).name] == seed["reader_password"])
        iam = tomllib.loads(mounts[NAME + "-iam-config-orion"]["k6.toml"])
        self.assertEqual(iam["work_connections"][0]["protocol"], "ad")
        dex = json.loads(mounts[NAME + "-dex"]["config.json"])
        self.assertTrue(dex["oauth2"]["skipApprovalScreen"])
        self.assertTrue(dex["oauth2"]["pkce"]["enforce"])
        self.assertEqual(dex["web"], {"http": "127.0.0.1:18454"})
        self.assertEqual([c["type"] for c in dex["connectors"]], ["authproxy"])
        self.assertEqual(set(mounts[NAME + "-dex"]), {"config.json"})
        negotiate = mounts[NAME + "-dex-kerberos"]
        self.assertEqual(negotiate["http.keytab"], b"private-test-http-credential")
        self.assertNotIn("http_key", seed)
        self.assertIn("Require user alex@EXAMPLE.ORG", negotiate["httpd.conf"])
        self.assertIn("GssapiAllowedMech krb5", negotiate["httpd.conf"])
        for header in ("User", "User-Id", "User-Email", "User-Name", "Group"):
            self.assertIn(f"RequestHeader unset X-Remote-{header} early", negotiate["httpd.conf"])
        pod, = [call.args[0]["spec"]["template"]["spec"] for call in campaign.create.call_args_list
                if call.args[0]["kind"] == "Deployment" and call.args[0]["metadata"]["name"] == NAME + "-dex"]
        backend, front = pod["containers"]
        self.assertTrue(front["securityContext"]["readOnlyRootFilesystem"])
        env = {item["name"]: item.get("value") for item in front["env"]}
        self.assertEqual(env.get("KRB5RCACHEDIR"), "/tmp")
        self.assertNotIn("KRB5RCACHETYPE", env)
        self.assertNotIn("KRB5RCACHENAME", env)
        cache, = [item for item in front["volumeMounts"] if item["mountPath"] == env["KRB5RCACHEDIR"]]
        self.assertFalse(cache.get("readOnly"))
        volume, = [item for item in pod["volumes"] if item["name"] == cache["name"]]
        self.assertEqual(volume["emptyDir"]["medium"], "Memory")
        self.assertNotIn(cache["name"], {item["name"] for item in backend["volumeMounts"]})
        self.assertNotIn("private-test-http-credential", str(campaign.state))
        for value in (seed["password"], seed["reader_password"], seed["export_password"]):
            self.assertFalse(value in str(iam) or value in str(dex))

    def test_refuse_before_provisioning(self):
        for origin in ("http://127.0.0.1:1234", "https://localhost:1234", ORIGIN + "/",
                       ORIGIN + "?q=1", "https://127.0.0.1:65536", "https://127.0.0.1:443"):
            with self.subTest(origin=origin), self.assertRaises(Refused):
                self.provision(origin=origin)
        for change in ({"ldap_endpoint": "ldap://directory:6360"},
                       {"ldap_endpoint": "ldaps://other.example.org:6360"}, {"saml_metadata": ""}):
            with self.assertRaises(Refused):
                self.provision(peers=PEERS | change)
        for clients in ({}, CLIENTS | {"northwind": CLIENTS["northwindsso"]},
                        CLIENTS | {"extra": "x" * 32}, CLIENTS | {"northwind": "x" * 31}):
            with self.assertRaises(Refused):
                self.provision(clients=clients)
        self.campaign.state["images"]["roles"][RECOVERY_ROLE]["abi"]["paths"] = ["/app/bin/oodhive-monolith"]
        with self.assertRaises(Refused):
            self.provision()
        self.campaign.state["images"]["roles"].clear()
        with self.assertRaises(Refused):
            self.provision()
        self.campaign.r.cli.assert_not_called()
        self.campaign.sql.assert_not_called()
        self.campaign.secret.assert_not_called()
        self.campaign.create.assert_not_called()

    def test_bad_scope_or_rollout_never_reaches_forward(self):
        self.campaign.state["values"]["database"] = "other"
        with self.assertRaises(Refused):
            self.provision()
        self.campaign.sql.assert_not_called()
        self.campaign.state["values"]["database"] = "k6_" + RUN
        self.campaign.rollout.side_effect = Refused("ROLLOUT_FAILED")
        with self.assertRaisesRegex(Refused, "ROLLOUT_FAILED"):
            self.provision()
        self.campaign.forward.assert_not_called()

    def test_admission_binds_service_writer_and_both_issuers(self):
        ready = {"service": "work-connect-service", "status": "ready", "checks": {"database": {"status": "ok"}}}
        with (patch.object(bridge, "_get") as get, patch.object(bridge.ssl, "create_default_context") as tls,
              patch.object(bridge, "_admit_callback") as landing):
            get.side_effect = [ready, discovery("northwind"), discovery("northwindsso")]
            bridge._admit(self.pki / "ca.crt", 18446)
            tls.assert_called_once_with(cafile=str(self.pki / "ca.crt"))
            self.assertEqual(landing.call_args_list, [call(tls.return_value, 18446, slug) for slug in CLIENTS])
            self.assertEqual([c.args[2] for c in get.call_args_list],
                             ["/work-connect/ready"] + [f"/work-connect/{s}/.well-known/openid-configuration"
                                                        for s in CLIENTS])
            for bad in (ready | {"service": "other"}, ready | {"status": True}, ready | {"checks": {}},
                        ready | {"checks": {"database": {"status": "disabled"}}}):
                get.side_effect = [bad]
                with self.assertRaises(Refused):
                    bridge._admit(self.pki / "ca.crt", 18446)
            for bad in (discovery("northwind"), discovery("northwindsso") | {"jwks_uri": "https://other"},
                        discovery("northwindsso") | {"code_challenge_methods_supported": "S256"}):
                get.side_effect = [ready, discovery("northwind"), bad]
                with self.assertRaises(Refused):
                    bridge._admit(self.pki / "ca.crt", 18446)

    @patch.object(bridge, "HTTPSConnection")
    def test_callback_admission_requires_private_static_html_and_no_redirect(self, connection):
        context = object()
        response = connection.return_value.getresponse.return_value
        headers = {"Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store",
                   "Referrer-Policy": "no-referrer"}
        response.status = 200
        response.headers = headers
        response.read.return_value = bridge.LANDING.encode()
        bridge._admit_callback(context, 18446, "northwind")
        connection.assert_called_once_with("127.0.0.1", 18446, context=context, timeout=10)
        connection.return_value.request.assert_called_once_with("GET", "/fixture/northwind/callback?probe=1")
        for status, changed, body in ((404, {}, b""), (302, {}, bridge.LANDING.encode()), (200, {}, b""),
                                     (200, {}, b"<html>probe=1</html>"),
                                     (200, {"Content-Type": "text/plain"}, bridge.LANDING.encode()),
                                     (200, {"Cache-Control": "public"}, bridge.LANDING.encode()),
                                     (200, {"Referrer-Policy": "origin"}, bridge.LANDING.encode())):
            response.status, response.headers = status, headers | changed
            response.read.return_value = body
            with self.assertRaises(Refused):
                bridge._admit_callback(context, 18446, "northwindsso")

    @patch.object(bridge, "HTTPSConnection")
    def test_admission_never_follows_redirects_or_accepts_untyped_payloads(self, connection):
        context = object()
        response = connection.return_value.getresponse.return_value
        for status, content_type, payload in ((302, "application/json", b"{}"), (200, "text/html", b"{}"),
                                              (200, "application/json", b"[]"), (200, "application/json", b"{"),
                                              (200, "application/json", b"{}" + b" " * 65536)):
            response.status = status
            response.headers.get_content_type.return_value = content_type
            response.read.return_value = payload
            with self.assertRaises(Refused):
                bridge._get(context, 18446, "/work-connect/ready")
        connection.assert_called_with("127.0.0.1", 18446, context=context, timeout=10)
        self.assertEqual(connection.return_value.request.call_count, 5)
        self.assertEqual(connection.return_value.close.call_count, 5)
