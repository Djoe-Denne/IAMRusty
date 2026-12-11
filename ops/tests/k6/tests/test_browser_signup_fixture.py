"""Offline custody and writer observations for browser-created password accounts."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import campaign as c
import binaries as b

RUN = "a" * 32
SUBJECT = "00000000-0000-4000-8000-000000000001"


class BrowserSignupFixtureTests(unittest.TestCase):
    def parent(self, directory):
        parent = c.Campaign(Mock(directory=Path(directory), state={"run_id": RUN}))
        parent.session_replica = Mock(writer="writer")
        parent.scenario = Mock()
        parent.http = Mock(return_value=(200, b""))
        row = dict(id=SUBJECT, primary=True, verified=False, refreshes=0,
                   sessions=0, verifications=1, signups=1)
        parent.sql = Mock(side_effect=[json.dumps([row]), "t"] * len(c.BROWSER_SIGNUP_ACCOUNTS))
        return parent, row

    def test_setup_case_precedes_writer_observation_and_only_expected_credentials_escape(self):
        with tempfile.TemporaryDirectory() as directory:
            parent, row = self.parent(directory)

            def observe(*_):
                self.assertEqual(parent.scenario.call_count, 1)
                return json.dumps([row]) if parent.sql.call_count % 2 else "t"

            parent.sql.side_effect = observe
            with patch.object(c, "fixture_event_token", return_value="v" * 32) as token:
                accounts = parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            setup, = parent.scenario.call_args.args
            self.assertEqual(setup, "auth-browser-signup-setup")
            private = parent.scenario.call_args.kwargs["browser_account"]
            self.assertEqual(private["run_id"], RUN)
            self.assertEqual([item["case"] for item in private["accounts"]], list(accounts))
            for item in private["accounts"]:
                self.assertEqual(accounts[item["case"]],
                                 dict(id=SUBJECT, email=item["email"], password=item["password"]))
            self.assertEqual(token.call_count, len(c.BROWSER_SIGNUP_ACCOUNTS))
            self.assertTrue(all(call.args[0].startswith("https://127.0.0.1:18443/iam/api/auth/verify?")
                                for call in parent.http.call_args_list))
            self.assertTrue(all(call.kwargs["method"] == "GET" for call in parent.http.call_args_list))
            self.assertTrue(all(call.args[0].startswith("SELECT ") for call in parent.sql.call_args_list))

    def test_writer_cardinality_and_verification_fail_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            for field, value in (("primary", False), ("verified", True), ("refreshes", 1),
                                 ("sessions", 1), ("verifications", 0), ("signups", 2),
                                 ("id", "invalid")):
                with self.subTest(field=field):
                    parent, row = self.parent(directory)
                    row[field] = value
                    parent.sql.side_effect = [json.dumps([row])]
                    with self.assertRaises(b.Refused):
                        parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
                    parent.http.assert_not_called()
            for rows in ([], [row, row]):
                parent, _ = self.parent(directory)
                parent.sql.side_effect = [json.dumps(rows)]
                with self.assertRaises(b.Refused):
                    parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            parent, _ = self.parent(directory)
            parent.http.return_value = (400, b"")
            with patch.object(c, "fixture_event_token", return_value="v" * 32):
                with self.assertRaises(b.Refused):
                    parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            parent, row = self.parent(directory)
            parent.sql.side_effect = [json.dumps([row]), "f"]
            with patch.object(c, "fixture_event_token", return_value="v" * 32):
                with self.assertRaises(b.Refused):
                    parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))

    def test_setup_failure_stops_before_observation_or_verification(self):
        with tempfile.TemporaryDirectory() as directory:
            parent, _ = self.parent(directory)
            parent.scenario.side_effect = b.Refused("synthetic setup failure")
            with self.assertRaises(b.Refused):
                parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            parent.sql.assert_not_called()
            parent.http.assert_not_called()


@unittest.skipUnless(shutil.which("node"), "Node required for offline protocol assertions")
class BrowserSignupScriptTests(unittest.TestCase):
    def test_signatures_bound_jars_closed_input_and_pending_state_oracles(self):
        root = Path(__file__).resolve().parents[1]
        result = subprocess.run(
            [shutil.which("node"), str(root / "tests/browser-signup-probe.cjs"), str(root)],
            capture_output=True, text=True, encoding="utf-8", timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "browser signup offline protocol: PASS")


if __name__ == "__main__":
    unittest.main()
