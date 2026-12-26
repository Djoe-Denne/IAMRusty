"""Offline custody and writer observations for browser-created password accounts."""
from contextlib import nullcontext
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import campaign as c
import binaries as b

RUN = "a" * 32
SUBJECT = "00000000-0000-4000-8000-000000000001"


class BrowserSignupFixtureTests(unittest.TestCase):
    def parent(self, directory):
        parent = c.Campaign(Mock(directory=Path(directory), state={"run_id": RUN}))
        parent.session_replica = Mock(writer="writer")
        parent.mailbox = Mock()
        parent.receive = Mock(side_effect=lambda recipients: {email: "a1" * 32 for email in recipients})
        parent.mailbox.capture.return_value = nullcontext(parent.receive)
        parent.scenario = Mock()
        parent.http = Mock(return_value=(200, b""))
        row = dict(id=SUBJECT, primary=True, verified=False, refreshes=0,
                   sessions=0, verifications=1, signups=1)
        count = len(c.BROWSER_SIGNUP_ACCOUNTS)
        parent.sql = Mock(side_effect=[json.dumps([row])] * count + ["t"] * count)
        return parent, row

    def test_setup_case_precedes_writer_observation_and_only_expected_credentials_escape(self):
        with tempfile.TemporaryDirectory() as directory:
            parent, row = self.parent(directory)

            def observe(query, _):
                self.assertEqual(parent.scenario.call_count, 1)
                return "t" if query.startswith("SELECT is_verified") else json.dumps([row])

            parent.sql.side_effect = observe
            accounts = parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            setup, = parent.scenario.call_args.args
            self.assertEqual(setup, "auth-browser-signup-setup")
            private = parent.scenario.call_args.kwargs["browser_account"]
            self.assertEqual(private["run_id"], RUN)
            self.assertEqual([item["case"] for item in private["accounts"]], list(accounts))
            for item in private["accounts"]:
                self.assertEqual(accounts[item["case"]],
                                 dict(id=SUBJECT, email=item["email"], password=item["password"]))
            parent.mailbox.capture.assert_called_once_with("user_signed_up", [a["email"] for a in private["accounts"]])
            parent.receive.assert_called_once_with({a["email"]: SUBJECT for a in private["accounts"]})
            self.assertEqual(parent.http.call_count, len(c.BROWSER_SIGNUP_ACCOUNTS))
            self.assertTrue(all(call.args[0] == "https://127.0.0.1:18443/iam/api/auth/verify"
                                for call in parent.http.call_args_list))
            self.assertTrue(all(call.kwargs["method"] == "POST" for call in parent.http.call_args_list))
            self.assertTrue(all(call.kwargs["payload"]["token"] == "a1" * 32
                                for call in parent.http.call_args_list))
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
            with self.assertRaises(b.Refused):
                parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            parent, row = self.parent(directory)
            parent.sql.side_effect = [json.dumps([row])] * len(c.BROWSER_SIGNUP_ACCOUNTS) + ["f"]
            with self.assertRaises(b.Refused):
                parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))

    def test_delivery_failure_stops_signup_before_any_verification(self):
        with tempfile.TemporaryDirectory() as directory:
            parent, _ = self.parent(directory)
            parent.receive.side_effect = b.Refused("SMTP_UNPROVEN")
            with self.assertRaisesRegex(b.Refused, "SMTP_UNPROVEN"):
                parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            parent.http.assert_not_called()

    def test_setup_failure_stops_before_observation_or_verification(self):
        with tempfile.TemporaryDirectory() as directory:
            parent, _ = self.parent(directory)
            parent.scenario.side_effect = b.Refused("synthetic setup failure")
            with self.assertRaises(b.Refused):
                parent.prepare_browser_accounts(list(c.BROWSER_SIGNUP_ACCOUNTS))
            parent.sql.assert_not_called()
            parent.http.assert_not_called()


if __name__ == "__main__":
    unittest.main()
