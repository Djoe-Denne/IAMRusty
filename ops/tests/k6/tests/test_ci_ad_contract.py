"""The AD peer is a test-only protocol counterpart, never a Microsoft result."""
import io
import json
from pathlib import Path
import sys
import unittest
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import ad_peer as peer
import ad_lab
import campaign_browser
import evidence
from binaries import Refused


def uid(n):
    return str(uuid.UUID(int=n))


class DirectoryContract(unittest.TestCase):
    def setUp(self):
        self.seed = ad_lab.material()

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

    def test_wire_receipt_requires_post_bind_rename_and_ordered_generation_restart(self):
        events = ["short", "upn", "rechecked-initial", "invalid-bind", "rechecked-renamed", "absent-disabled",
                  "who-mutable", "who-mismatch", "guid-changed", "rechecked-recreated", "absent-moved", "outage",
                  "rechecked-restored", "complete-1", "interrupted", "complete-2"]
        ad_lab.verify_peer(events)
        for event in events:
            with self.subTest(missing=event), self.assertRaisesRegex(Refused, "E2E_AD_WIRE"):
                ad_lab.verify_peer([value for value in events if value != event])
        for extra in ("unexpected-operation", "guid-changed"):
            with self.subTest(extra=extra), self.assertRaisesRegex(Refused, "E2E_AD_WIRE"):
                ad_lab.verify_peer([*events, extra])
        for wrong in (events[::-1], [*events, "complete-2"], [*events, "interrupted"]):
            with self.assertRaisesRegex(Refused, "E2E_AD_RESTART"):
                ad_lab.verify_peer(wrong)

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
                     "oidc-independent-password", "oidc-unlinked", "oidc-local-factor", "oidc-no-foreign-grant"):
            self.assertEqual(case["checks"][name], "functional")


if __name__ == "__main__":
    unittest.main()
