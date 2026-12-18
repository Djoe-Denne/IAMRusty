"""Offline peer provisioning checks. No cluster, peer process or network."""
import base64
from collections import Counter
import json
from pathlib import Path
import secrets
import shutil
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import work_connect_peers as peers
from binaries import Refused


BRIDGE = "https://127.0.0.1:18446"
IDP = "https://localhost:18447"
ENTITY = "https://sso.example.org/idp"


def metadata(certificate):
    # Structural stand-in only. WorkConnect owns cryptographic XMLDSig validation.
    cert = "".join(certificate.splitlines()[1:-1])
    key = f"<ds:KeyInfo><ds:X509Data><ds:X509Certificate>{cert}</ds:X509Certificate></ds:X509Data></ds:KeyInfo>"
    return f"""<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata"
        xmlns:ds="http://www.w3.org/2000/09/xmldsig#" entityID="{ENTITY}" ID="_run">
      <ds:Signature><ds:SignedInfo><ds:Reference URI="#_run">
        <ds:DigestValue>YWJj</ds:DigestValue></ds:Reference></ds:SignedInfo>
        <ds:SignatureValue>YWJj</ds:SignatureValue>{key}</ds:Signature>
      <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
        <md:KeyDescriptor use="signing">{key}</md:KeyDescriptor>
        <md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect"
          Location="{IDP}/simplesaml/module.php/saml/idp/singleSignOnService"/>
      </md:IDPSSODescriptor></md:EntityDescriptor>""".encode()


class ObservationTests(unittest.TestCase):
    def test_digest_pins_match_the_native_fixture_images(self):
        for role, fixture in (("saml", "saml_idp"), ("openldap", "openldap")):
            source = (peers.FIXTURES / fixture / "testcontainer.rs").read_text(encoding="utf-8")
            repository, pin = peers.IMAGES[role].split(":", 1)
            self.assertIn(f'"{repository}"', source)
            self.assertIn(f'"{pin}"', source)

    def test_metadata_must_match_this_peer_and_signing_certificate(self):
        cert = ssl.DER_cert_to_PEM_cert(b"fixture signing certificate")
        raw = metadata(cert)
        self.assertEqual(peers._metadata(raw, IDP, cert), raw.decode())
        for invalid in (
            raw.replace(ENTITY.encode(), b"https://other.invalid"),
            raw.replace(IDP.encode(), b"https://127.0.0.1:18447"),
            raw.replace(b"ds:Signature>", b"ds:Other>"),
            raw.replace(b"#_run", b"#other"),
            raw.replace(b"YWJj", b""),
            raw.replace(b"IDPSSODescriptor", b"SPSSODescriptor"),
            metadata(ssl.DER_cert_to_PEM_cert(b"old run")),
            b"<!DOCTYPE md:EntityDescriptor>" + raw,
            b"<malformed",
            b"x" * (peers.MAX_METADATA + 1),
        ):
            with self.assertRaises(Refused):
                peers._metadata(invalid, IDP, cert)

    def test_no_remote_or_ambiguous_origins_and_no_multiline_ldif(self):
        campaign = Mock()
        for bridge, idp, password in (
            (IDP, IDP, "test"), ("http://127.0.0.1:18446", IDP, "test"),
            ("https://localhost:18446", IDP, "test"), (BRIDGE, "https://127.0.0.1:18447", "test"),
            (BRIDGE, "https://localhost:18448", "test"), (BRIDGE, IDP + "/path", "test"),
            (BRIDGE, "https://localhost:65536", "test"), (BRIDGE, "https://else.invalid:443", "test"),
            (BRIDGE, IDP, ""), (BRIDGE, IDP, "a\nuid: other"),
        ):
            with self.assertRaises(Refused):
                peers.create_peers(campaign, bridge_origin=bridge, saml_origin=idp, password=password)
        self.assertFalse(campaign.mock_calls)

    @patch.object(peers.time, "sleep")
    @patch.object(peers, "HTTPSConnection")
    def test_observer_never_follows_redirects_or_retries_untrusted_tls(self, connection, sleep):
        context = ssl.create_default_context()
        client = connection.return_value
        client.getresponse.return_value.status = 302
        with self.assertRaises(Refused):
            peers._observe(context, "")
        client.request.side_effect = ssl.SSLCertVerificationError()
        with self.assertRaises(Refused):
            peers._observe(context, "")
        self.assertEqual(connection.call_count, 2)
        self.assertEqual(client.close.call_count, 2)
        sleep.assert_not_called()

    @patch.object(peers.time, "sleep")
    @patch.object(peers, "HTTPSConnection")
    def test_transient_unavailability_then_ready(self, connection, sleep):
        cert = ssl.DER_cert_to_PEM_cert(b"fixture signing certificate")
        response = Mock(status=200)
        response.read.return_value = metadata(cert)
        connection.return_value.getresponse.side_effect = [Mock(status=503), response]
        self.assertEqual(peers._observe(ssl.create_default_context(), cert), metadata(cert).decode())
        sleep.assert_called_once()
        self.assertEqual(connection.return_value.close.call_count, 2)

    @patch.object(peers.time, "sleep")
    @patch.object(peers, "HTTPSConnection")
    def test_connection_refused_has_a_finite_budget(self, connection, sleep):
        connection.return_value.request.side_effect = ConnectionRefusedError()
        with self.assertRaisesRegex(Refused, "TIMEOUT"):
            peers._observe(ssl.create_default_context(), "")
        self.assertEqual(connection.call_count, peers.ATTEMPTS)
        self.assertEqual(connection.return_value.close.call_count, peers.ATTEMPTS)


@unittest.skipUnless(shutil.which("openssl"), "requires the hosted OpenSSL CLI")
class PeerMaterialTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.campaign = Mock(root=Path(directory.name))
        run = secrets.token_hex(16)
        self.campaign.state = {"run_id": run, "name": "k6-" + run}
        self.campaign.r.cli.side_effect = self.cli
        self.pki = self.campaign.root / "private/pki"
        self.pki.mkdir(parents=True)
        self.cli("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-noenc", "-days", "1",
                             "-subj", "/CN=offline", "-addext", "basicConstraints=critical,CA:TRUE",
                             "-keyout", str(self.pki / "ca.key"), "-out", str(self.pki / "ca.crt")])

    def cli(self, name, args):
        self.assertEqual(name, "openssl")
        return subprocess.run([name, *args], check=True, capture_output=True, timeout=30).stdout

    def assert_read_only_startup(self, role, spec):
        uid = 911 if role == "openldap" else 33
        self.assertEqual(spec["securityContext"], {
            "runAsNonRoot": True, "runAsUser": uid, "runAsGroup": uid, "fsGroup": uid,
            "seccompProfile": {"type": "RuntimeDefault"},
        })
        self.assertNotIn("initContainers", spec)
        container, = spec["containers"]
        capabilities = {"drop": ["ALL"]}
        if role == "saml":
            capabilities["add"] = ["NET_BIND_SERVICE"]
        self.assertEqual(container["securityContext"], {
            "allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True, "capabilities": capabilities,
        })
        volumes = {volume["name"]: volume for volume in spec["volumes"]}
        scratch = set()
        projected = {}
        for mount in container["volumeMounts"]:
            volume = volumes[mount["name"]]
            if "emptyDir" in volume:
                self.assertFalse(mount.get("readOnly"))
                self.assertEqual(volume["emptyDir"], {"sizeLimit": "128Mi"})
                scratch.add(mount["mountPath"])
            else:
                self.assertTrue(mount["readOnly"])
                self.assertEqual(volume["secret"]["defaultMode"], 0o440)
                projected[mount["mountPath"]] = mount.get("subPath")
        env = {entry["name"]: entry.get("value") for entry in container["env"]}
        if role == "openldap":
            self.assertEqual(scratch, {"/run", "/tmp", "/etc/openldap/slapd.d",
                                       "/var/lib/openldap/openldap-data", "/var/lib/openldap/run"})
            self.assertNotIn("command", container)
            self.assertEqual(container["args"], ["--pre-startup-cmd", "mkdir -p /run/ldap-modules /run/ldap-schemas"])
            self.assertEqual(env["OPENLDAP_MODULES_DIR"], "/run/ldap-modules")
            self.assertEqual(env["OPENLDAP_SCHEMAS_DIR"], "/run/ldap-schemas")
            self.assertEqual(env["OPENLDAP_URLS"], "ldaps://:6360")
            self.assertEqual(env["LDAPTLS_REQCERT"], "demand")
            self.assertEqual(projected[env["LDAPTLS_CACERT"]], "ca.crt")
            self.assertEqual(projected["/container/services/openldap/assets/certs/tls.key"], "tls.key")
        else:
            self.assertEqual(scratch, {"/tmp", "/run/apache2", "/run/lock/apache2", "/var/log/apache2",
                                       "/var/cache/simplesamlphp", "/var/simplesamlphp/data",
                                       "/var/simplesamlphp/ticketcache"})
            self.assertEqual(container["command"], ["apache2-foreground"])
            self.assertEqual(projected["/etc/ssl/certs/local.pem"], "local.pem")
            self.assertIn("/etc/ssl/private", projected)
            self.assertEqual(projected["/var/simplesamlphp/cert/idp.key"], "idp.key")

    @patch.object(peers, "HTTPSConnection")
    def test_pinned_peers_private_inputs_verified_ca_and_receipts(self, connection):
        password = secrets.token_urlsafe(24)
        campaign = self.campaign
        response = connection.return_value.getresponse.return_value
        response.status = 200
        response.read.side_effect = lambda limit: metadata(campaign.secret.call_args.args[1]["idp.crt"])[:limit]
        result = peers.create_peers(campaign, bridge_origin=BRIDGE, saml_origin=IDP, password=password)
        self.assertEqual(set(result), {"ldap_endpoint", "ldap_ca", "saml_metadata", "saml_certificate", "saml_entity_id"})
        self.assertTrue(all(isinstance(value, str) for value in result.values()))
        ldap, saml = [call.args[1] for call in campaign.secret.call_args_list]
        self.assertEqual(result["saml_entity_id"], ENTITY)
        self.assertEqual(result["saml_metadata"], metadata(saml["idp.crt"]).decode())
        self.assertEqual(result["saml_certificate"], saml["idp.crt"])
        self.assertEqual(result["ldap_ca"], (self.pki / "ca.crt").read_text())
        self.assertEqual(result["ldap_endpoint"], f"ldaps://{campaign.state['name']}-openldap.{peers.NS}.svc.cluster.local:6360")
        self.assertTrue(password == ldap["bind"] and password in ldap["90-user.ldif"])
        self.assertIn("entryUUID by self read", ldap["66-self.ldif"])
        self.assertIn("exampleauth:StaticSource", saml["authsources.php"])
        self.assertIn("/work-connect/northwindsso", saml["saml20-sp-remote.php"])
        self.assertTrue(saml["local.key"] != saml["idp.key"] != ldap["tls.key"])
        self.assertTrue(all("ca.key" not in peer for peer in (ldap, saml)))
        for key, check, host in (("openldap", "-verify_hostname", result["ldap_endpoint"][8:-5]),
                                 ("saml", "-verify_hostname", "localhost")):
            self.cli("openssl", ["verify", "-CAfile", str(self.pki / "ca.crt"), check, host,
                                 str(self.pki / "peers" / (key + ".crt"))])
        with self.assertRaises(subprocess.CalledProcessError):
            self.cli("openssl", ["verify", "-CAfile", str(self.pki / "ca.crt"), "-verify_ip", "127.0.0.1",
                                 str(self.pki / "peers/saml.crt")])
        self.assertEqual(connection.call_args.args, ("localhost", 18447))
        context = connection.call_args.kwargs["context"]
        self.assertTrue(context.check_hostname)
        self.assertEqual(context.verify_mode, ssl.CERT_REQUIRED)
        self.assertEqual(context.get_ca_certs(binary_form=True), [ssl.PEM_cert_to_DER_cert(result["ldap_ca"])])
        connection.return_value.request.assert_called_once_with("GET", "/simplesaml/module.php/saml/idp/metadata")
        response.read.assert_called_once_with(peers.MAX_METADATA + 1)
        campaign.forward.assert_called_once_with("saml", 18447, 443)
        resources = [call.args[0] for call in campaign.create.call_args_list]
        self.assertEqual(Counter(item["kind"] for item in resources), {"Deployment": 2, "NetworkPolicy": 2, "Service": 1})
        self.assertEqual(campaign.rollout.call_count, 2)
        for item in resources:
            if item["kind"] == "Deployment":
                pod = item["spec"]["template"]
                role = pod["metadata"]["labels"]["aiforall.dev/k6-role"]
                self.assertEqual(item["metadata"]["name"], campaign.state["name"] + "-" + role)
                self.assert_read_only_startup(role, pod["spec"])
                self.assertFalse(pod["spec"]["automountServiceAccountToken"])
                container = pod["spec"]["containers"][0]
                self.assertRegex(container["image"], r"@sha256:[a-f0-9]{64}$")
                self.assertEqual(container["image"], campaign.state["work_connect_peers"][role])
                self.assertIn("readinessProbe", container)
                if role == "saml":
                    env = {entry["name"]: entry.get("value") for entry in container["env"]}
                    self.assertEqual(env["WORK_TEST_BASE"], "https://localhost:18447/simplesaml/")
                    self.assertEqual(env["WORK_TEST_ORIGIN"], "https://127.0.0.1:18446")
                else:
                    self.assertIn("entryUUID", container["readinessProbe"]["exec"]["command"][-1])
            elif item["kind"] == "NetworkPolicy":
                self.assertEqual(item["spec"]["egress"], [])
                if item["metadata"]["name"].endswith("-openldap"):
                    self.assertEqual(item["spec"]["ingress"], [{
                        "ports": [{"protocol": "TCP", "port": 6360}],
                        "from": [{"podSelector": {"matchLabels": {
                            "aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role,
                        }}} for role in ("work-connect", "work-orion")],
                    }])
                else:
                    self.assertEqual(item["spec"]["ingress"], [])
        projected = json.dumps([result, resources, campaign.state, [c.args for c in campaign.r.cli.call_args_list]])
        for private in (password, base64.b64encode(password.encode()).decode(), "PRIVATE KEY",
                        saml["SSP_SECRET_SALT"], saml["SSP_ADMIN_PASSWORD"]):
            self.assertFalse(private in projected)
        with self.assertRaises(Refused):
            peers.create_peers(campaign, bridge_origin=BRIDGE, saml_origin=IDP, password=password)
        self.assertEqual(campaign.secret.call_count, 2)
