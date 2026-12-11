"""Offline browser OAuth wiring checks; not a deployed OAuth verdict."""
import base64
import hashlib
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[4]
RUN = "a" * 32
ORIGIN = "https://127.0.0.1:18443"


class BrowserOAuthReplacementTests(unittest.TestCase):
    def test_approved_provider_correspondence_and_pkce_for_both_browser_purposes(self):
        spec = importlib.util.spec_from_file_location(
            "browser_oauth_simulator", ROOT / "ops/tests/support/oauth-idp-simulator.py")
        simulator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(simulator)
        provider = simulator.Provider("client12345678", "secret123456789012345", RUN,
                                      edge_origin=ORIGIN, fixture_profile="hosted-link-email")
        verifier = "v" * 43
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
        subjects = []
        for purpose in ("signup-callback", "callback"):
            redirect = ORIGIN + "/iam/api/auth/github/" + purpose
            auth = dict(response_type="code", client_id=provider.client_id, state="browser-state",
                        redirect_uri=redirect, code_challenge_method="S256", code_challenge=challenge)
            code = provider.authorize(auth)
            exchange = dict(grant_type="authorization_code", client_id=provider.client_id,
                            client_secret=provider.secret, redirect_uri=redirect, code=code,
                            code_verifier=verifier)
            token = provider.exchange(exchange)["access_token"]
            profile = provider.profile("Bearer " + token)
            self.assertEqual(profile["email"], RUN + "@example.invalid")
            self.assertIs(profile["email_verified"], True)
            subjects.append(profile["id"])
            with self.assertRaises(simulator.Rejected):
                provider.exchange(exchange)
            code = provider.authorize(auth)
            with self.assertRaises(simulator.Rejected):
                provider.exchange({**exchange, "code": code, "code_verifier": "z" * 43})
            with self.assertRaises(simulator.Rejected):
                provider.authorize({**auth, "fixture_account": "unapproved"})
        self.assertEqual(subjects[0], subjects[1])
        self.assertEqual(provider.observations()["pkce_validated"], 2)

    def test_registered_browser_script_has_no_legacy_authority(self):
        source = (ROOT / "ops/tests/k6/scenarios/auth/oauth-browser.js").read_text()
        self.assertNotIn("result.access_token", source)
        self.assertNotIn("/iam/api/auth/gitlab", source)
        self.assertIn("github_signup_start", source)
        self.assertIn("github_start", source)
        self.assertIn("session-proof-required", source)
        self.assertIn("provider-no-credentials", source)


if __name__ == "__main__":
    unittest.main()
