"""Offline migration assertions, not deployed LINK qualification."""
from pathlib import Path
import unittest

K6 = Path(__file__).resolve().parents[1]


class BrowserLinkReplacementTests(unittest.TestCase):
    def test_registered_link_witness_uses_current_browser_protocol_without_platform_tokens(self):
        source = (K6 / "scenarios/auth/provider-link-email.js").read_text()
        self.assertNotIn("account.access_token", source)
        self.assertNotIn("owner.token", source)
        self.assertNotIn("/provider-signup/confirm", source)
        self.assertIn("K6_BROWSER_FIXTURE_FILE", source)
        self.assertIn("/iam/api/me/email-addresses", source)
        self.assertIn("githubLink('complete'", source)
        self.assertIn("githubLink('confirm'", source)
        self.assertIn("preview-no-write", source)

    def test_browser_helper_keeps_callback_scoped_and_on_the_owner_jar(self):
        source = (K6 / "lib/browser-session.js").read_text()
        self.assertIn("githubCallback(url, name)", source)
        self.assertIn("BROWSER_CALLBACK_INVALID", source)
        self.assertIn("githubLink(stage, name)", source)
        self.assertIn("BROWSER_LINK_STAGE_INVALID", source)


if __name__ == "__main__":
    unittest.main()
