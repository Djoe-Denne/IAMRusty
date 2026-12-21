"""Keep live Samba evidence distinct from the injected negative protocol cases."""
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import ad_peer as peer
import ad_lab
import campaign_browser
import evidence
import samba_dc
from binaries import Refused


def uid(n):
    return str(uuid.UUID(int=n))


class DirectoryContract(unittest.TestCase):
    def setUp(self):
        self.seed = ad_lab.material()
        self.seed.update({name: uid(i) for i, name in enumerate(("reader", "person", "primary", "team"), start=10)})

    def test_only_declared_simple_binds_and_search_phases_are_available(self):
        auth = peer.Login(self.seed, "initial")
        reader = self.seed["reader"]
        bind = peer.bind_request
        self.assertEqual(auth.answer(0x60, bind("{" + reader + "}", self.seed["reader_password"])),
                         [(0x61, peer.OK)])
        with self.assertRaises(peer.Rejected):
            auth.answer(0x66, b"")
        with self.assertRaises(peer.Rejected):
            peer.Login(self.seed, "initial").answer(0x77, peer.field(0x80, peer.WHO))
        refused = peer.Login(self.seed, "initial").answer(0x60, bind("{" + reader + "}", "invalid"))
        self.assertEqual(refused, [(0x61, peer.INVALID)])
        self.assertNotIn(self.seed["reader_password"], repr(refused))

    def test_two_valid_login_names_and_the_sid_are_bound_to_the_same_account(self):
        for phase, name in (("initial", b"alex"), ("initial", b"alex@example.org"),
                            ("renamed", b"sam"), ("renamed", b"sam@example.org")):
            with self.subTest(phase=phase, name=name):
                auth = peer.Login(self.seed, phase)
                self.assertEqual(auth.principal(name), self.seed["person"])
                self.assertEqual(auth.who(), b"u:S-1-5-21-1-2-3-1024")
        self.assertIsNone(peer.Login(self.seed, "renamed").principal(b"alex"))
        self.assertIsNone(peer.Login(self.seed, "disabled").principal(b"sam"))
        self.assertIsNone(peer.Login(self.seed, "moved").principal(b"sam"))
        self.assertNotEqual(peer.Login(self.seed, "recreated").principal(b"sam"), self.seed["person"])
        self.assertEqual(peer.Login(self.seed, "mutable").who(), b"u:EXAMPLE\\sam")
        self.assertNotEqual(peer.Login(self.seed, "mismatch").who(), peer.Login(self.seed, "renamed").who())

    def test_truncation_or_an_oversized_frame_never_produces_an_operation(self):
        for data in (b"\x30\x80", b"\x30\x82\xff\xff", b"\x30\x07\x02\x01", b"\x31\x00"):
            with self.subTest(size=len(data)), self.assertRaises((peer.Rejected, EOFError)):
                peer.request(io.BytesIO(data))

    def test_generation_is_independently_sealed_and_credentials_are_not_in_the_manifest(self):
        binding = dict(scope=dict(organization=uid(1), population=uid(2), source=uid(3)),
                       kind="Ad", fingerprint=[4] * 32, epoch=1, config=1, enabled=True)
        first, second = [ad_lab.manifest(binding, self.seed, n) for n in (1, 2)]
        self.assertEqual(first["binding"], binding)
        self.assertNotEqual(first["export_id"], second["export_id"])
        self.assertNotEqual(first["projection"], second["projection"])
        for name in ("password", "reader_password", "export_password"):
            self.assertNotIn(self.seed[name], json.dumps([first, second]))
        for key in ("person", "team", "primary"):
            changed = dict(self.seed, **{key: str(uuid.uuid4())})
            self.assertNotEqual(first["projection"], ad_lab.manifest(binding, changed, 1)["projection"])
        self.assertNotEqual(self.seed["reader_password"], self.seed["export_password"])
        self.assertNotEqual(self.seed["reader_password"], self.seed["password"])
        with self.assertRaises(ValueError):
            ad_lab.manifest(binding, self.seed, 3)

    def test_changed_or_removed_object_prevents_each_sealed_transition(self):
        db = Mock()
        person = {"objectGUID": [uuid.UUID(self.seed["person"]).bytes_le], "uSNChanged": [b"7"],
                  "userAccountControl": [b"514"]}
        group = {"objectGUID": [uuid.UUID(self.seed["team"]).bytes_le], "uSNChanged": [b"8"]}
        with tempfile.TemporaryDirectory() as directory, patch.object(samba_dc, "STATE", Path(directory)):
            db.search.return_value = [person, group]
            samba_dc.seal(db, uid(19))
            db.reset_mock()
            db.search.return_value = [group, person]
            samba_dc.unchanged(db)
            for phase in ("interrupted", "resumed", "recreated"):
                for rows in ([person, group | {"uSNChanged": [b"9"]}], [person]):
                    db.search.return_value = rows
                    with self.subTest(phase=phase, count=len(rows)), self.assertRaises(peer.Rejected):
                        samba_dc.change(db, phase, self.seed)
            db.modify_ldif.assert_not_called()
            db.add_remove_group_members.assert_not_called()
            db.deleteuser.assert_not_called()
            db.disable_account.assert_not_called()
            db.rename.assert_not_called()

    def test_samba_audit_rejects_remote_changes_and_never_returns_record_contents(self):
        def line(kind, **data):
            return json.dumps({"type": kind, kind: data | {"private": "withheld"}}) + "\n"

        with tempfile.TemporaryDirectory() as directory, patch.object(samba_dc, "STATE", Path(directory)):
            path = Path(directory) / "audit"
            baseline = line("dsdbChange", remoteAddress=None, operation="Modify") + line(
                "Authentication", serviceDescription="LDAP", authDescription="simple bind/TLS",
                status="NT_STATUS_OK", becameAccount="export-reader")
            path.write_text(baseline, encoding="utf-8")
            self.assertEqual(list(samba_dc.events()), ["export"])
            for operation in ("Modify", "Add", "Delete", "Rename"):
                path.write_text(baseline + line("dsdbChange", remoteAddress="loopback", operation=operation),
                                encoding="utf-8")
                with self.assertRaises(peer.Rejected):
                    list(samba_dc.events())
            path.write_text(baseline.replace("simple bind/TLS", "simple bind"), encoding="utf-8")
            with self.assertRaises(peer.Rejected):
                list(samba_dc.events())

    def test_only_real_binds_and_ordered_sealed_reads_prove_the_journey(self):
        bound = ["reader", "renamed", "reader"]
        phases = {name: [] for name in ad_lab.PHASES}
        phases.update(unticketed=["tgt", "http-ticket"] + ["reader", "original", "reader"] * 3 +
                      ["reader", "invalid"], disabled=bound, mutable=["reader"], outage=["reader"],
                      sealed=bound, interrupted=["export"], recreated=["export"], closed=bound)
        faults = ["who-mutable", "who-mismatch", "guid-changed", "outage", "interrupted"]
        before = [401, 303] * 4
        after = [*before, 401]
        facts = ad_lab.verify_peer(phases, faults, before, after)
        self.assertEqual(facts["kerberos_callbacks"], 4)
        self.assertEqual(facts["samba_exports"], 2)
        for name, entries in phases.items():
            for i in range(len(entries)):
                with self.subTest(phase=name, removed=i), self.assertRaises(Refused):
                    ad_lab.verify_peer(phases | {name: entries[:i] + entries[i + 1:]}, faults, before, after)
        for bad in (faults[::-1], [*faults, "unexpected-operation"], [*faults, "guid-changed"]):
            with self.assertRaises(Refused):
                ad_lab.verify_peer(phases, bad, before, after)
        for first, last in ((before, before), (before, [*after, 303]), (before[:-2], after),
                            ([303] * 4, after), (before, [401] * 9)):
            with self.assertRaises(Refused):
                ad_lab.verify_peer(phases, faults, first, last)
        with self.assertRaises(Refused):
            ad_lab.verify_peer(phases | {"resumed": ["export"]}, faults, before, after)

    def test_operator_sequence_and_browser_evidence_belong_to_the_ad_case(self):
        case = evidence.CATALOG[evidence.AD_CASE]
        self.assertEqual(case["lifecycle"], "work-ad-contract")
        self.assertEqual(case["phase"], "Chromium")
        self.assertEqual(case["timeout_seconds"], campaign_browser.DIRECTORY_TIMEOUTS[evidence.AD_CASE])
        # Ten independent administrator operations each take a challenge and a request.
        self.assertEqual(case["requests"], len(ad_lab.PHASES) + 2 * 10)
        self.assertEqual(len(set(ad_lab.PHASES)), len(ad_lab.PHASES))
        for name in ("sid-mismatch-denied", "mutable-name-denied", "same-account-after-rename",
                     "ad-incomplete-preserves-access", "ad-withdrawal-on-resume", "oidc-navigation-unreachable",
                     "oidc-independent-password", "oidc-unlinked", "oidc-local-factor", "oidc-no-foreign-grant",
                     "kerberos-domain-ready", "kerberos-no-ticket", "kerberos-fallback-local-factor",
                     "kerberos-fallback-account", "phase-sealed"):
            self.assertEqual(case["checks"][name], "functional")


if __name__ == "__main__":
    unittest.main()
