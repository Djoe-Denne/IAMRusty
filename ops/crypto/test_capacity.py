"""Accounting controls only: no timers, provider, network or process inputs."""
import unittest

from capacity import validate


def fixture():
    def window(seconds, rate):
        return {"seconds": seconds, "rate": rate, "offered": seconds * rate,
                "completed": 2, "within_window": 1, "shed": seconds * rate - 4,
                "scheduler_missed": 1, "timeout": 1, "mismatch": 0, "unavailable": 0,
                "peak_in_flight": 2, "through_drain_ns": (seconds + 1) * 1_000_000_000}

    return {"workers": 2, "memory_kib": 524288, "kind": "iam-password-component",
            "scheduler": "native-deadline-v2", "provider_denied": True, "warmup": window(3, 60),
            "measured": window(12, 60), "overload": window(2, 120)}


class ObservationTests(unittest.TestCase):
    def test_completion_and_drain_have_different_denominators(self):
        row = validate(fixture(), "pilot-2")["measured"]
        self.assertAlmostEqual(row["in_window_per_second"], 1 / 12)
        self.assertAlmostEqual(row["through_drain_per_second"], 2 / 13)

    def test_missing_failures_and_changed_profiles_cannot_be_counted_as_success(self):
        for field, value in (("timeout", 0), ("within_window", 3), ("peak_in_flight", 3),
                             ("unavailable", False), ("through_drain_ns", 1), ("scheduler_missed", 0)):
            report = fixture()
            report["measured"][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate(report, "pilot-2")
        for phase in ("steady-2", "pilot-4"):
            with self.subTest(phase=phase), self.assertRaises(ValueError):
                validate(fixture(), phase)
        for field, value in (("memory_kib", 65536), ("provider_denied", 1), ("scheduler", "other")):
            report = fixture()
            report[field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate(report, "pilot-2")
