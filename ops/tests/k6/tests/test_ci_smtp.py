"""Synthetic hosted mail receipts. No SMTP, kubectl, crypto or service process."""
import base64
from contextlib import nullcontext
from datetime import datetime, timezone
from email import policy
from email.message import EmailMessage
from hashlib import sha256
import html
import inspect
import json
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch
from urllib.parse import quote

import yaml

CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(CI))
import binaries as b
import campaign as c
import inputs

RUN = "a" * 32
OWNER = "00000000-0000-4000-8000-000000000001"
OTHER = "00000000-0000-4000-8000-000000000002"
ORG = "00000000-0000-4000-8000-000000000003"
ORIGIN = "https://127.0.0.1:18443"
SIGNUP = "user_signed_up"
RESET = "password_reset_requested"
PROFILE = "profile_email_verification_requested"
INVITE = "invitation_created"
SUBJECTS = {
    SIGNUP: "Welcome ! Please validate your email",
    RESET: "Password Reset Requested",
    PROFILE: "Verify a saved AIForAll email address",
    INVITE: "Your invitation to join an organization on oodhive",
}
RECIPIENTS = {
    SIGNUP: f"{RUN}-auth-browser-logout@example.invalid",
    RESET: f"{RUN}-auth-browser-recovery-cutoff@example.invalid",
    PROFILE: f"{RUN}-link-omitted@example.invalid",
    INVITE: f"{RUN}-owner-attested@example.invalid",
}
PROOF = "c1" * 32
FRAGMENT = base64.urlsafe_b64encode(b"p" * 32).decode().rstrip("=")
KEY_ID = base64.urlsafe_b64encode(b"k" * 32).decode().rstrip("=")


def parent(directory="unused"):
    state = dict(run_id=RUN, name=f"k6-{RUN}", values=inputs.fresh(RUN),
                 resources=[], completed_cases=[], process_evidence={})
    result = c.Campaign(Mock(directory=Path(directory), state=state))
    result.session_replica = Mock(writer=f"k6_{RUN}")
    result.sql = Mock(return_value=sha256(PROOF.encode()).hexdigest())
    return result


def receipt(purpose, *, address=None, plain=None, link=None, headers=None, number=1, cte="quoted-printable"):
    address = address or RECIPIENTS[purpose]
    urls = {
        SIGNUP: "https://www.oodhive.org/verify-email?email=" + quote(address) + "&token=" + PROOF,
        RESET: ORIGIN + "/reset-password#token=" + PROOF,
        PROFILE: ORIGIN + "/account/settings#" + FRAGMENT,
        INVITE: ORIGIN + "/invitations#token=" + PROOF,
    }
    url = urls[purpose]
    message = EmailMessage(policy=policy.SMTP)
    sender = f"k6-{RUN}@example.invalid"
    for key, value in ({"From": f"Telegraph <{sender}>", "To": address,
                        "Subject": SUBJECTS[purpose]} | (headers or {})).items():
        message[key] = value
    message.set_content(plain or f"Verification Link: {url}\n\n{url}\n", cte=cte)
    href = html.escape(link or url).replace("/", "&#x2F;")
    message.add_alternative(f'<p>✓ <a href="{href}">Continue</a></p>', subtype="html", cte=cte)
    return {"ID": "m" * 42 + str(number) + "=@mailhog.example",
            "Created": datetime.now(timezone.utc).isoformat(),
            "To": [dict(zip(("Mailbox", "Domain"), address.split("@")))],
            "Raw": {"To": [address], "From": sender, "Data": message.as_string()}}


def page(*items):
    return json.dumps(dict(total=len(items), count=len(items), start=0, items=items)).encode()


class HostedMailContractTests(unittest.TestCase):
    def test_isolated_queue_and_private_event_routing(self):
        names = yaml.safe_load((CI / "values.yaml").read_text())["localstack"]["queues"]
        self.assertCountEqual(names, ["user-events", "sentinel-sync-events", "telegraph-events"])
        queue = tomllib.loads(inputs.configuration(inputs.fresh(RUN))[0]["iam"])["queue"]
        self.assertEqual(queue["default_queues"], ["user-events"])
        for event in (SIGNUP, RESET, PROFILE):
            self.assertEqual(queue["queues"][event], ["telegraph-events"])
        self.assertEqual(queue["queues"]["user_email_verified"], ["user-events"])
        self.assertEqual(queue["queues"]["authenticator_changed"], ["user-events"])

    def test_campaign_never_recovers_links_from_event_payloads(self):
        source = inspect.getsource(c.Campaign)
        self.assertNotIn("fixture_event_token(", source)
        self.assertNotIn("SELECT payload_json->>'verification_url'", source)

    def test_transient_manifests_are_absent_even_when_commands_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            campaign = parent(tmp)
            private = Path(tmp) / "private"
            private.mkdir()
            campaign.r.k.side_effect = b.Refused("synthetic create failed")
            campaign.r.cli.side_effect = b.Refused("synthetic render failed")
            with self.assertRaises(b.Refused):
                campaign.secret("fixture", {"receiver": "never-persist"})
            with self.assertRaises(b.Refused):
                campaign.render("chart", {"private": "never-persist"})
            self.assertEqual(list(private.iterdir()), [])
            for command in (campaign.r.k, campaign.r.cli):
                self.assertNotIn("never-persist", str(command.call_args.args))

    def test_mail_is_independent_of_full_companion_selection(self):
        required = {shard for shard in c.SHARDS if c.shard_needs_mail(c.evidence.CATALOG, shard)}
        self.assertEqual(required, set(c.SHARDS) - {"transport-oauth"})
        self.assertFalse(c.shard_needs_companions(c.evidence.CATALOG, "browser-protection"))
        self.assertTrue(c.shard_needs_mail(c.evidence.CATALOG))
        pair = ["auth-invitation-create", "auth-invitation-accept"]
        self.assertTrue(c.shard_needs_companions(pair))
        self.assertTrue(c.shard_needs_mail(pair))

    def test_sidecar_is_pinned_memory_only_and_confined_to_telegraph_loopback(self):
        sidecar = c.recovery_mesh.mailbox_container()
        locked = json.loads((CI / "fixtures.lock.json").read_bytes())["mailhog"]
        self.assertRegex(locked, r"^mailhog/mailhog@sha256:[0-9a-f]{64}$")
        self.assertEqual(sidecar["image"], locked)
        self.assertEqual(sidecar["name"], "mailhog")
        env = {item["name"]: item["value"] for item in sidecar["env"]}
        self.assertEqual(env["MH_STORAGE"], "memory")
        self.assertEqual(env["MH_SMTP_BIND_ADDR"], "127.0.0.1:1025")
        for key in ("MH_API_BIND_ADDR", "MH_UI_BIND_ADDR"):
            self.assertEqual(env[key], "127.0.0.1:8025")
        self.assertNotIn("MH_OUTGOING_SMTP", env)
        self.assertFalse(sidecar.get("ports"))
        self.assertFalse(sidecar.get("volumeMounts"))
        self.assertIn(">/dev/null 2>&1", sidecar["command"][-1])
        self.assertTrue(sidecar["securityContext"]["readOnlyRootFilesystem"])
        self.assertFalse(sidecar["securityContext"]["allowPrivilegeEscalation"])
        self.assertEqual(sidecar["securityContext"]["capabilities"]["drop"], ["ALL"])

    def test_provisioning_uses_only_admitted_template_blobs_and_separate_disposable_material(self):
        import smtp_mailbox as mail
        campaign = parent()
        campaign.state["images"] = {"target_sha": "f" * 40}
        campaign.secret = Mock()
        campaign.create = Mock()
        private_der = bytes.fromhex("302e020100300506032b656e04220420") + b"s" * 32
        public_der = bytes.fromhex("302a300506032b656e032100") + b"p" * 32
        campaign.r.cli.side_effect = [private_der, public_der]

        def blob(revision, path):
            self.assertEqual(revision, "f" * 40)
            self.assertTrue(path.startswith("services/Telegraph/resources/"))
            if path.endswith(".toml"):
                name = Path(path).stem
                return f'[email]\nsubject = "{SUBJECTS[name]}"\ntemplate = "{name}"\nmode = "html"\n'
            return "checked-in " + path

        with patch.object(mail, "_blob", side_effect=blob) as source:
            box = mail.provision(campaign)
        self.assertEqual(source.call_count, 12)
        self.assertEqual(box.subjects, SUBJECTS)
        name = f"k6-{RUN}"
        secrets = dict(item.args for item in campaign.secret.call_args_list)
        self.assertEqual(set(secrets), {name + suffix for suffix in
                                       ("-delivery-private", "-delivery-public", "-reset-delivery")})
        private = base64.urlsafe_b64encode(private_der[-32:]).decode().rstrip("=")
        public = base64.urlsafe_b64encode(public_der[-32:]).decode().rstrip("=")
        self.assertEqual(secrets[name + "-delivery-private"], {"key": private})
        self.assertEqual(secrets[name + "-delivery-public"], {"key": public})
        self.assertNotEqual(secrets[name + "-reset-delivery"]["token"], private)
        self.assertEqual(campaign.r.cli.call_args.kwargs["stdin"], private_der)
        self.assertNotIn(private_der, campaign.r.cli.call_args.args)
        config, = campaign.create.call_args.args
        self.assertEqual(config["kind"], "ConfigMap")
        self.assertEqual(config["metadata"]["name"], name + "-mail-resources")
        self.assertEqual(set(config["data"]), {purpose + suffix for purpose in SUBJECTS
                                               for suffix in (".toml", "_email.txt", "_email.html")})
        for value in (private, secrets[name + "-reset-delivery"]["token"]):
            self.assertNotIn(value, str(campaign.state) + str(config) + str(vars(box)))

    def test_missing_templates_or_unexpected_key_format_fail_before_deployment(self):
        import smtp_mailbox as mail
        campaign = parent()
        campaign.state["images"] = {"target_sha": "f" * 40}
        campaign.secret = Mock()
        campaign.create = Mock()
        with patch.object(mail, "_blob", return_value=""):
            with self.assertRaises(b.Refused):
                mail.provision(campaign)
        campaign.r.cli.side_effect = [b"wrong-key-format", b"arbitrary"]
        with self.assertRaises(b.Refused):
            mail.receiver_keys(campaign.r)
        campaign.create.assert_not_called()
        campaign.secret.assert_not_called()

    def test_recovery_starts_observation_before_request_and_rejects_missing_mail_before_cutoff(self):
        campaign = parent()
        campaign.session_replica.subscriber = "subscriber"
        campaign.sql.return_value = "0"
        account = {"id": OTHER, "email": RECIPIENTS[RESET]}
        trace = []
        campaign.http = Mock(side_effect=lambda *a, **k: (trace.append("request") or 200, b""))
        campaign.mailbox = Mock()
        receive = Mock(side_effect=b.Refused("SMTP_UNPROVEN"))
        campaign.mailbox.capture.side_effect = lambda *a: trace.append("capture") or nullcontext(receive)
        with self.assertRaisesRegex(b.Refused, "SMTP_UNPROVEN"):
            campaign.run_browser_recovery(account)
        self.assertEqual(trace, ["capture", "request"])
        campaign.mailbox.capture.assert_called_once_with(RESET, [account["email"]])
        receive.assert_called_once_with({account["email"]: OTHER})
        self.assertFalse(any("LOCK TABLE" in call.args[0] for call in campaign.sql.call_args_list))


class MailboxTests(unittest.TestCase):
    def setUp(self):
        import smtp_mailbox as mail
        self.mail = mail
        self.parent = parent()
        self.box = mail.Mailbox(self.parent, SUBJECTS, KEY_ID)
        self.deleted = 0
        self.inbox = page()

        def request(*, delete=False):
            if delete:
                self.deleted += 1
                self.inbox = page()
                return b"200"
            return self.inbox

        self.box._request = Mock(side_effect=request)

    def deliver(self, purpose, *messages, identities=None):
        expected = identities or {RECIPIENTS[purpose]: ORG if purpose == INVITE else OTHER}
        with self.box.capture(purpose, list(expected)) as receive:
            self.inbox = page(*(messages or [receipt(purpose)]))
            return receive(expected, inviter=OWNER if purpose == INVITE else None)

    def test_all_four_purposes_require_exact_mime_and_published_writer_verifier(self):
        for event, table in [(SIGNUP, "user_email_verification"), (RESET, "password_reset_tokens"),
                             (PROFILE, "profile_email_verifications"), (INVITE, "organization_invitations")]:
            with self.subTest(event=event):
                token = FRAGMENT if event == PROFILE else PROOF
                self.parent.sql.return_value = sha256(token.encode()).hexdigest()
                self.assertEqual(self.deliver(event), {RECIPIENTS[event]: token})
                query, database = self.parent.sql.call_args.args
                self.assertEqual(database, "k6_" + RUN + ("_hive" if event == INVITE else ""))
                for part in (table, "rustycog_outbox_events", "published", "delivery", "version", KEY_ID,
                             RECIPIENTS[event], event, ORG if event == INVITE else OTHER, "expires_at"):
                    self.assertIn(part, query)
                self.assertNotIn(token, query)
                self.assertNotIn(token, str(self.parent.state))
                self.assertNotIn("LIMIT 1", query.upper())
                if event == INVITE:
                    self.assertIn(OWNER, query)
                    self.assertIn("invitation_id", query)
                    self.assertIn("Pending", query)
                elif event == RESET:
                    self.assertIn("password_reset_delivery_events", query)
                    self.assertIn("used_at IS NULL", query)
                elif event == PROFILE:
                    self.assertIn("confirmed_at IS NULL", query)
                else:
                    self.assertIn("consumed_at IS NULL", query)
        self.assertEqual(self.deleted, 4)

    def test_signup_batch_is_order_independent_and_requires_every_intended_recipient(self):
        recipients = {RECIPIENTS[SIGNUP]: OWNER, RECIPIENTS[INVITE]: OTHER}
        with self.box.capture(SIGNUP, list(recipients)) as receive:
            one = receipt(SIGNUP, address=RECIPIENTS[INVITE], cte="base64")
            two = receipt(SIGNUP, number=2)
            self.box._request.side_effect = [page(one), page(one, two), page(two, one), b"200", page()]
            values = receive(recipients)
        self.assertEqual(values, dict.fromkeys(recipients, PROOF))
        self.assertEqual(self.parent.sql.call_count, 2)

    def test_missing_stale_wrong_ambiguous_malformed_or_changed_receipts_are_rejected_and_destroyed(self):
        def invalid_messages():
            good = receipt(INVITE)
            wrong = RECIPIENTS[SIGNUP]
            yield page(receipt(INVITE, address=wrong))
            yield page(receipt(INVITE, headers={"To": wrong}))
            yield page(receipt(INVITE, headers={"Cc": wrong}))
            yield page(receipt(INVITE, headers={"Subject": SUBJECTS[RESET]}))
            yield page(receipt(INVITE, headers={"From": wrong}))
            yield page(good | {"Raw": good["Raw"] | {"To": [RECIPIENTS[INVITE], wrong]}})
            yield page(good | {"To": [{"Mailbox": "other", "Domain": "example.invalid"}]})
            yield page(good | {"Created": "2021-01-01T00:00:00Z"})
            yield page(good | {"Created": "2099-01-01T00:00:00Z"})
            yield page(good | {"Raw": good["Raw"] | {"Data": "private-" + PROOF}})
            yield page(good, good)
            yield page(good, receipt(INVITE, number=2))
            yield page(good, receipt(RESET, number=2))
            yield page(receipt(INVITE, link=ORIGIN + "/invitations#token=" + "1" * 64))
            yield page(receipt(INVITE, plain=ORIGIN + "/invitations?token=" + PROOF))
            for prefix in ("http://127.0.0.1:18443/invitations#token=", ORIGIN + "/invitations/?t=",
                           ORIGIN + "/reset-password#token=", "https://wrong.test/invitations#token="):
                yield page(receipt(INVITE, plain=prefix + PROOF, link=prefix + PROOF))
            yield b'{"total":1,"count":0,"start":0,"items":[]}'
            yield b'{"total":0,"count":0,"start":0,"items":[],"items":[]}'
            yield b"not-json"

        for index in range(20):
            with self.subTest(index=index), self.assertRaises(b.Refused) as refused:
                with self.box.capture(INVITE, [RECIPIENTS[INVITE]]) as receive:
                    self.inbox = list(invalid_messages())[index]
                    receive({RECIPIENTS[INVITE]: ORG}, inviter=OWNER)
            self.assertNotIn(PROOF, str(refused.exception))
            self.assertEqual(self.inbox, page())
        self.assertEqual(self.deleted, 20)

    def test_reject_stale_baseline_and_dispose_after_failure_before_read(self):
        self.inbox = page(receipt(RESET))
        with self.assertRaises(b.Refused):
            with self.box.capture(RESET, [RECIPIENTS[RESET]]):
                self.fail("A stale mailbox must not admit the stimulus")
        self.assertEqual(self.inbox, page())
        with self.assertRaisesRegex(b.Refused, "CHILD_FAILED"):
            with self.box.capture(RESET, [RECIPIENTS[RESET]]):
                self.inbox = page(receipt(RESET))
                raise b.Refused("CHILD_FAILED")
        self.assertEqual(self.deleted, 2)
        self.parent.sql.assert_not_called()

    def test_writer_mismatch_duplicate_or_unproven_deletion_prevents_use(self):
        for value in ("", "b" * 64, PROOF, "a" * 64 + "\n" + "b" * 64):
            self.parent.sql.return_value = value
            with self.assertRaises(b.Refused):
                self.deliver(RESET)
            self.assertEqual(self.inbox, page())
        self.parent.sql.return_value = sha256(PROOF.encode()).hexdigest()
        with self.assertRaises(b.Refused):
            with self.box.capture(RESET, [RECIPIENTS[RESET]]) as receive:
                message = receipt(RESET)
                self.box._request.side_effect = [page(message), page(message), b"200", page(message)]
                receive({RECIPIENTS[RESET]: OTHER})
        self.assertTrue(self.parent.state["mail_cleanup_failed"])

    def test_pod_custody_and_loopback_only(self):
        box = self.mail.Mailbox(self.parent, SUBJECTS, KEY_ID)
        pod = {"metadata": {"name": f"k6-{RUN}-mesh-telegraph-rs-pod", "uid": OWNER,
                            "labels": {"aiforall.dev/k6-run": RUN, "aiforall.dev/k6-role": "mesh-telegraph"}},
               "status": {"containerStatuses": [
                   {"name": "mailhog", "ready": True, "restartCount": 0},
                   {"name": "telegraph", "ready": True, "restartCount": 0}]}}
        self.parent.pod = Mock(return_value=pod)
        self.parent.r.k.return_value = page()
        box._request()
        self.parent.pod.assert_called_once_with("mesh-telegraph")
        args, = self.parent.r.k.call_args.args
        self.assertEqual(args[:5], ["exec", pod["metadata"]["name"], "-c", "telegraph", "--"])
        self.assertIn("--noproxy", args)
        self.assertIn("--max-filesize", args)
        self.assertTrue(args[-1].startswith("http://127.0.0.1:8025/api/v2/messages"))
        for key, value in (("uid", OTHER), ("labels", {"aiforall.dev/k6-run": "b" * 32})):
            with patch.dict(pod["metadata"], {key: value}), self.assertRaises(b.Refused):
                box._request(delete=True)
        pod["status"]["containerStatuses"][0]["restartCount"] = 1
        with self.assertRaises(b.Refused):
            box._request()
        self.assertEqual(self.parent.r.k.call_count, 1)


class InvitationLifecycleTests(unittest.TestCase):
    def setUp(self):
        self.parent = parent()
        self.parent.sql.return_value = "t"
        self.parent._run_private_fixture = Mock()
        self.parent.work_organization = Mock(return_value=ORG)
        self.parent.require_projection = Mock()
        self.accounts = {"auth-browser-logout": dict(id=OWNER, email=RECIPIENTS[SIGNUP], password="one"),
                         "owner-attested": dict(id=OTHER, email=RECIPIENTS[INVITE], password="two")}
        self.receive = Mock(return_value={RECIPIENTS[INVITE]: PROOF})
        self.parent.mailbox = Mock()
        self.parent.mailbox.capture.return_value = nullcontext(self.receive)
        self.parent.scenario = Mock(side_effect=lambda case, **kw: self.parent.state["completed_cases"].append(case))

    def test_creation_and_acceptance_require_a_new_nonmember_receipt_between_them(self):
        fixture, delivery = self.parent.run_invitation_create(self.accounts)
        self.assertEqual(self.parent.state["completed_cases"], ["auth-invitation-create"])
        self.parent._run_private_fixture.assert_called_once()
        self.assertEqual(self.parent._run_private_fixture.call_args.args[:2],
                         ("auth-browser-logout", self.accounts["auth-browser-logout"]))
        self.assertIn("organization_members", self.parent.sql.call_args.args[0])
        self.parent.mailbox.capture.assert_called_once_with(INVITE, [RECIPIENTS[INVITE]])
        self.receive.assert_called_once_with({RECIPIENTS[INVITE]: ORG}, inviter=OWNER)
        self.assertEqual(delivery, dict(run_id=RUN, recipient=RECIPIENTS[INVITE], organization=ORG, token=PROOF))
        self.assertNotIn(PROOF, str(self.parent.scenario.call_args))
        self.parent.run_invitation_accept(fixture, delivery)
        self.parent.scenario.assert_called_with("auth-invitation-accept", browser_account=fixture, delivery=delivery)
        self.parent.require_projection.assert_called_once_with(ORG, "member_joined")
        self.assertNotIn(PROOF, str(self.parent.state))

    def test_existing_membership_identity_drift_and_missing_creation_block_consumption(self):
        self.parent.sql.return_value = "f"
        with self.assertRaises(b.Refused):
            self.parent.run_invitation_create(self.accounts)
        self.parent.scenario.assert_not_called()
        self.parent.sql.return_value = "t"
        fixture, delivery = self.parent.run_invitation_create(self.accounts)
        for wrong in ({"organization": OTHER}, {"recipient": RECIPIENTS[SIGNUP]}, {"run_id": "b" * 32}):
            with self.assertRaises(b.Refused):
                self.parent.run_invitation_accept(fixture, delivery | wrong)
        self.parent.state["completed_cases"].clear()
        with self.assertRaises(b.Refused):
            self.parent.run_invitation_accept(fixture, delivery)
        self.assertEqual(self.parent.scenario.call_count, 1)

    def test_one_time_k6_files_disappear_on_child_failure(self):
        for case, key in [("auth-invitation-accept", "K6_INVITATION_DELIVERY_FILE"),
                          (c.PROFILE_CONFIRM_CASE, "K6_PROFILE_CONFIRMATION_FILE"),
                          (c.BROWSER_RECOVERY_CASE, "K6_BROWSER_RECOVERY_FILE")]:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as tmp:
                campaign = parent(tmp)
                campaign.state.update(tools={"k6": {"path": "unexecuted", "sha256": "pinned"}})
                campaign.public.mkdir()
                output = Path(tmp) / "private/cases" / case
                private = output / "private"
                private.mkdir(parents=True)
                delivery = dict(run_id=RUN, token=PROOF)
                if case == "auth-invitation-accept":
                    delivery.update(organization=ORG, recipient=RECIPIENTS[INVITE])
                elif case == c.PROFILE_CONFIRM_CASE:
                    delivery.update(token=FRAGMENT)
                else:
                    delivery.update(new_password="unused")
                child = Mock(code=1, cleanup=True)

                def fail(argv, *, env, **kwargs):
                    self.assertNotIn(delivery["token"], str(argv) + str(env))
                    path = Path(env[key])
                    self.assertEqual(path.parent, private)
                    self.assertEqual(json.loads(path.read_bytes()), delivery)
                    raise b.Refused("CHILD_FAILED")

                child.execute.side_effect = fail
                extras = {"browser_recovery" if case == c.BROWSER_RECOVERY_CASE else "delivery": delivery}
                record = {"lifecycle": "standard", "script": "unused.js", "timeout_seconds": 1}
                with patch.dict(c.evidence.CATALOG, {case: record}), patch.object(c, "new_output", return_value=output), \
                     patch.object(c, "Child", return_value=child), \
                     patch.object(c, "sha", side_effect=lambda path: "pinned" if path == "unexecuted" else b.sha(path)):
                    with self.assertRaisesRegex(b.Refused, "CHILD_FAILED"):
                        campaign.scenario(case, browser_account={}, **extras)
                child.execute.assert_called_once()
                self.assertEqual(list(private.iterdir()), [])
                self.assertNotIn(delivery["token"], str(campaign.state))
                self.assertNotIn(delivery["token"], (campaign.public / "processes.json").read_text())


if __name__ == "__main__":
    unittest.main()
