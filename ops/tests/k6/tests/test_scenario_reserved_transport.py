"""Offline checks for the internal one-worker schedule and its evidence boundary."""
from dataclasses import replace
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
from binaries import Refused
import campaign as c
from reserved_budget import TransportPhase
from session_cutoff import AUTHORITY_COUNTER, HostedRecovery, IAM_DOWNSTREAM_COUNTER


class ReservedTransportTests(unittest.TestCase):
    def setUp(self):
        self.run_id = "a" * 32
        self.edge = ("edge-pod", "edge-container", 0)
        self.worker = ("worker-pod", "worker-container", 0, "worker")
        self.authority = ("iam-pod", "iam-container", 0)
        self.parent = c.Campaign(Mock(directory=Path("unused"), state={
            "run_id": self.run_id, "edge_identity": list(self.edge), "replica_bootstrap": True,
            "certificate_phase": "good", "restoration": "NOT_REQUIRED",
        }))
        self.parent.identity = Mock(return_value=self.edge)
        self.parent.reserved_transport_topology = Mock(return_value=c.ReservedTransportTopology(
            self.edge, self.authority, ("10.96.0.10", "10.96.0.11"),
            (("POST", c.recovery_mesh.RESERVED_PATH, "session_authority"),),
        ))
        self.parent.snapshot = Mock(return_value={IAM_DOWNSTREAM_COUNTER: 0})
        self.parent.start_recovery_controls = Mock()
        self.parent.restore = Mock()
        self.parent.publish = Mock()
        self.controls = self.parent.start_recovery_controls.return_value
        self.controls.nominal.return_value = ({"legacy_revoked": True}, "fixture-only")
        self.controls.late_response.return_value = {"downstream_calls": 0}
        self.controls.degraded.return_value = {"authority_calls": 2}
        self.controls.authority_calls.return_value = 0
        self.controls.gateway_identity.return_value = self.worker

    def receipt(self, phase):
        return c.ReservedTransportAdmission(
            self.run_id, phase, self.edge, self.worker,
            (("POST", "/iam/internal/auth/session-liveness/fallback", "session_authority"),),
            self.authority,
        )

    def test_missing_admission_does_not_start_or_publish_controls(self):
        for admit in (None, Mock(return_value=None)):
            with self.subTest(admit=admit), self.assertRaisesRegex(Refused, "E2E_RESERVED_TRANSPORT_ADMISSION"):
                self.parent.qualify_reserved_transport(admit=admit)
        self.parent.start_recovery_controls.assert_not_called()
        self.parent.reserved_transport_topology.assert_not_called()
        self.parent.restore.assert_not_called()
        self.parent.publish.assert_not_called()

    def test_wrong_or_ambiguous_loaded_relay_cannot_admit(self):
        expected = self.receipt(TransportPhase.DIRECT_MIGRATION).private_forward_routes
        for routes in ((), expected * 2, (("POST", "/iam/internal/auth/session-liveness", "session_authority"),)):
            with self.subTest(routes=routes), self.assertRaisesRegex(Refused, "E2E_RESERVED_TRANSPORT_RELAY"):
                self.parent.qualify_reserved_transport(admit=lambda phase: replace(
                    self.receipt(phase), private_forward_routes=routes))
        self.parent.start_recovery_controls.assert_not_called()

    def test_missing_independent_downstream_observation_stops_before_stimuli(self):
        self.parent.snapshot.return_value = {}
        with self.assertRaisesRegex(Refused, "E2E_RESERVED_TRANSPORT_DOWNSTREAM"):
            self.parent.qualify_reserved_transport(admit=self.receipt)
        self.controls.nominal.assert_not_called()
        self.parent.restore.assert_called_once_with()

    def test_authority_observer_requires_one_independent_exact_counter(self):
        recovery = object.__new__(HostedRecovery)
        recovery.campaign = self.parent
        self.parent.http = Mock()
        counter = {"name": AUTHORITY_COUNTER, "value": 0}
        for data in ({}, {"stats": []}, {"stats": [counter, counter]},
                     {"stats": [{"name": IAM_DOWNSTREAM_COUNTER, "value": 0}]},
                     {"stats": [{"name": AUTHORITY_COUNTER, "value": False}]}):
            self.parent.http.return_value = (200, json.dumps(data).encode())
            with self.subTest(data=data), self.assertRaisesRegex(Refused, "E2E_RESET_AUTHORITY_COUNTER"):
                recovery.authority_calls()
        self.parent.http.return_value = (200, json.dumps({"stats": [counter]}).encode())
        self.assertEqual(recovery.authority_calls(), 0)

    def test_controls_are_ordered_without_companions_and_return_no_transport_verdict(self):
        timeline = Mock()
        admit = Mock(side_effect=self.receipt)
        topology = call.topology(expected_edge=self.edge, expected_authority=self.authority)
        for name, operation in (
            ("admit", admit), ("start", self.parent.start_recovery_controls),
            ("topology", self.parent.reserved_transport_topology),
            ("gateway", self.controls.gateway_identity),
            ("authority", self.controls.authority_calls), ("nominal", self.controls.nominal),
            ("late", self.controls.late_response), ("degraded", self.controls.degraded), ("restore", self.parent.restore),
        ):
            timeline.attach_mock(operation, name)
        with patch.object(c, "create_monolith") as monolith, patch.object(c, "create_standalone") as standalone, \
             patch.object(c, "create_mesh_companions") as mesh:
            result = self.parent.qualify_reserved_transport(admit=admit)
        self.assertEqual(timeline.mock_calls, [
            call.admit(TransportPhase.DIRECT_MIGRATION), topology, call.start(expected_gateway=self.worker),
            call.admit(TransportPhase.NOMINAL), topology, call.gateway(), call.authority(), call.nominal(),
            call.late("fixture-only"), call.admit(TransportPhase.DEGRADED), topology, call.gateway(),
            call.degraded(), call.restore(),
        ])
        for deploy in (monolith, standalone, mesh):
            deploy.assert_not_called()
        self.assertEqual(result["restoration"], "NOT_REQUIRED")
        self.assertNotIn("verdict", result)
        self.parent.publish.assert_not_called()

    def test_degraded_admission_refusal_still_restores_and_stops(self):
        def admit(phase):
            return None if phase is TransportPhase.DEGRADED else self.receipt(phase)

        with self.assertRaisesRegex(Refused, "E2E_RESERVED_TRANSPORT_ADMISSION"):
            self.parent.qualify_reserved_transport(admit=admit)
        self.controls.degraded.assert_not_called()
        self.parent.restore.assert_called_once_with()

    def test_worker_restart_after_nominal_stops_before_degraded(self):
        self.controls.gateway_identity.side_effect = [self.worker, (*self.worker[:2], 1, self.worker[3])]
        with self.assertRaisesRegex(Refused, "E2E_RESERVED_TRANSPORT_IDENTITY"):
            self.parent.qualify_reserved_transport(admit=self.receipt)
        self.controls.degraded.assert_not_called()
        self.parent.restore.assert_called_once_with()

    def test_topology_refusal_prevents_direct_control_even_with_phase_receipt(self):
        self.parent.reserved_transport_topology.side_effect = Refused("E2E_RESERVED_TOPOLOGY_IAM")
        with self.assertRaisesRegex(Refused, "E2E_RESERVED_TOPOLOGY_IAM"):
            self.parent.qualify_reserved_transport(admit=self.receipt)
        self.parent.start_recovery_controls.assert_not_called()

    def test_phase_receipt_cannot_repin_authority_after_nominal(self):
        def admit(phase):
            receipt = self.receipt(phase)
            if phase is TransportPhase.DEGRADED:
                return replace(receipt, authority_identity=("replacement", *self.authority[1:]))
            return receipt

        with self.assertRaisesRegex(Refused, "E2E_RESERVED_TRANSPORT_IDENTITY"):
            self.parent.qualify_reserved_transport(admit=admit)
        self.assertEqual(self.parent.reserved_transport_topology.call_count, 2)
        self.controls.degraded.assert_not_called()
        self.parent.restore.assert_called_once_with()
