"""Offline Helm contracts for opt-in browser lab dependencies."""

import unittest

from ops.tests import test_minimal_native_openbao as bao


class NativeBrowserDeclarationsTests(unittest.TestCase):
    render = bao.NativeOpenBaoDeclarationsTests.render

    def test_oauth_uses_a_scoped_token_file_without_generated_service_env(self):
        objects = self.render(
            "applications.enabled=true",
            "applications.services.oauth-connect.enabled=true",
            "applications.oauthOpenBao=true",
            "buildTag=browser-test",
            inventory=True,
        )
        deployment = next(obj for obj in objects if obj["kind"] == "Deployment"
                          and obj["metadata"]["name"] == "oauth-connect")
        pod = deployment["spec"]["template"]["spec"]
        self.assertFalse(pod["automountServiceAccountToken"])
        self.assertFalse(pod["enableServiceLinks"])
        self.assertEqual(pod["serviceAccountName"], "oauth-connect")
        agent = next(container for container in pod["initContainers"]
                     if container["name"] == "oauth-openbao-agent")
        self.assertEqual(agent["restartPolicy"], "Always")
        app = pod["containers"][0]
        self.assertNotIn("oauth-openbao-jwt", {mount["name"] for mount in app["volumeMounts"]})
        token = next(mount for mount in app["volumeMounts"] if mount["name"] == "oauth-openbao")
        self.assertTrue(token["readOnly"])
        self.assertTrue(app["readinessProbe"]["exec"]["command"][-1].endswith("/oauth-connect/ready"))

    def test_mailhog_is_local_and_telegraph_is_its_only_smtp_client(self):
        objects = self.render(
            "applications.enabled=true", "applications.mailhog=true", "buildTag=browser-test", inventory=True,
        )
        service = next(obj for obj in objects if obj["kind"] == "Service" and obj["metadata"]["name"] == "mailhog")
        self.assertEqual(service["spec"].get("type", "ClusterIP"), "ClusterIP")
        policy = next(obj for obj in objects if obj["kind"] == "NetworkPolicy"
                      and obj["metadata"]["name"] == "mailhog-telegraph")
        self.assertEqual(policy["spec"]["ingress"], [{
            "from": [{"podSelector": {"matchLabels": {"app.kubernetes.io/name": "telegraph"}}}],
            "ports": [{"port": 1025, "protocol": "TCP"}],
        }])
        self.assertEqual(policy["spec"]["egress"], [])


if __name__ == "__main__":
    unittest.main()
